// @vitest-environment jsdom
import type { DesktopPreviewFindResult, DesktopPreviewTabState } from "@goat2/contracts";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import type { Goat2AgentTabRequest } from "../components/preview/previewBridge";
import { threadKey } from "../host/threadIdentity.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
if (!Element.prototype.scrollTo) Element.prototype.scrollTo = () => undefined;

const findResultListeners = new Set<(event: DesktopPreviewFindResult) => void>();
const stateListeners = new Set<(tabId: string, state: DesktopPreviewTabState) => void>();
const agentListeners = new Set<(event: Goat2AgentTabRequest) => void>();
const bridgeCalls: Array<[string, ...unknown[]]> = [];
let finishIdle: (() => void) | undefined;
const finishIdleByTab = new Map<string, () => void>();
let replyBeforeClosedState = false;
let closedStateForFinish: DesktopPreviewTabState | undefined;

const recordCall =
  (name: string) =>
  async (...args: unknown[]) => {
    bridgeCalls.push([name, ...args]);
  };

const recordedMethods = [
  "setForwardedShortcuts", "createTab", "closeTab", "requestIdleTabCloseCancel", "cancelIdleTabClose",
  "registerWebview", "navigate", "goBack", "goForward", "refresh", "stopLoading", "zoomIn", "zoomOut",
  "resetZoom", "setZoomFactor", "hardReload", "setAudioMuted", "openDevTools", "findInPage", "stopFindInPage",
  "captureScreenshot", "revealArtifact", "copyArtifactToClipboard",
];

const fakePreview = Object.freeze({
  ...Object.fromEntries(recordedMethods.map((name) => [name, recordCall(name)])),
  reserveIdleTabClose: async (...args: unknown[]) => { bridgeCalls.push(["reserveIdleTabClose", ...args]); return "reserve"; },
  beginIdleTabCleanup: async () => true,
  finishIdleTabClose: async (tabId: string) => new Promise<boolean>((resolve) => { const finish = () => {
    const emitClosed = () => {
      if (closedStateForFinish) emitState(closedStateForFinish, tabId);
    };
    if (!replyBeforeClosedState) emitClosed();
    resolve(true);
    if (replyBeforeClosedState) setTimeout(emitClosed, 0);
  }; finishIdle = finish; finishIdleByTab.set(tabId, finish); }),
  getPreviewConfig: async (environmentId: string, profileId?: string) => {
    bridgeCalls.push(["getPreviewConfig", environmentId, profileId]);
    return {
      partition: profileId ? `persist:goat2-profile-${profileId}` : "persist:goat2-browser",
      webPreferences: "sandbox=yes",
    };
  },
  onStateChange: (listener: (tabId: string, state: DesktopPreviewTabState) => void) => {
    stateListeners.add(listener);
    return () => stateListeners.delete(listener);
  },
  onOpenLink: () => () => undefined,
  onAgentTab: (listener: (event: Goat2AgentTabRequest) => void) => {
    agentListeners.add(listener);
    return () => agentListeners.delete(listener);
  },
  onFindResult: (listener: (event: DesktopPreviewFindResult) => void) => {
    findResultListeners.add(listener);
    return () => {
      findResultListeners.delete(listener);
    };
  },
  recording: {
    startScreencast: recordCall("startScreencast"),
    stopScreencast: recordCall("stopScreencast"),
    save: recordCall("save"),
    onInput: () => () => undefined,
    onPrivate: () => () => undefined,
  },
});

(window as unknown as { goat2Desktop: unknown }).goat2Desktop = Object.freeze({
  platform: "darwin",
  preview: fakePreview,
});

if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}
if (typeof Element.prototype.getAnimations !== "function") {
  Element.prototype.getAnimations = () => [];
}
if (typeof window.matchMedia !== "function") {
  window.matchMedia = () =>
    ({
      matches: false,
      media: "",
      onchange: null,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      addListener: () => undefined,
      removeListener: () => undefined,
      dispatchEvent: () => false,
    }) as MediaQueryList;
}

const { setWebLocaleForTest } = await import("../i18n/index.ts");
const { acquireBrowserSurface, useBrowserSurfaceStore } = await import("./browserSurfaceStore");
const { dispatchPreviewAction } = await import("../components/preview/previewActionBus");
const { selectThreadRightPanelState, useRightPanelStore } = await import("../rightPanelStore");
const { V1Boundary } = await import("../V1Boundary");
const {
  openGoat2BrowserTab,
  readGoat2ThreadBrowser,
  removeGoat2BrowserTabs,
} = await import("../previewStateStore");
const { rightPanelThreadRef, V1ThreadRightPanel } = await import("../rightPanel/V1ThreadRightPanel");
const { Goat2BrowserHost, goat2RuntimeTabId } = await import("./Goat2BrowserHost");
const { DEFAULT_BROWSER_WARM_SOFT_CAP } = await import("./browserWarmSet");
const { HostProvider } = await import("../host/HostProvider");
const { PreviewSessionStack } = await import("../preview-sessions/PreviewSessionStack");
const { useAgentBrowserSessions } = await import("../preview-sessions/agentBrowserSessions");
const { V1BrowserTab } = await import("./V1BrowserTab");
const { runBrowserFindInPage } = await import("./browserFindAdapter");

const THREAD = "browser-find-and-profile";
const ref = rightPanelThreadRef(THREAD);
const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  useRightPanelStore.getState().removeThread(ref);
  const tabIds = Object.keys(readGoat2ThreadBrowser(ref).tabs);
  removeGoat2BrowserTabs(`${ref.environmentId}:${ref.threadId}`, tabIds);
  for (const id of Object.keys(useAgentBrowserSessions.getState().sessions)) {
    useAgentBrowserSessions.getState().close(id);
  }
  bridgeCalls.length = 0;
  finishIdle = undefined;
  finishIdleByTab.clear();
  replyBeforeClosedState = false;
  closedStateForFinish = undefined;
  findResultListeners.clear();
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function browserRoot(afterUnmount?: () => void) {
  const row = document.createElement("div");
  document.body.append(row);
  const root = createRoot(row);
  cleanups.push(() => {
    act(() => root.unmount());
    row.remove();
    afterUnmount?.();
  });
  return { row, root };
}

function openTab(tabId: string, url = "https://example.test/", guestRef = ref) {
  openGoat2BrowserTab(guestRef, tabId, url);
  useRightPanelStore.getState().openBrowser(guestRef, tabId);
  return goat2RuntimeTabId(guestRef, tabId);
}

describe("V1BrowserTab Cmd+F Find and Ask button", () => {
  function reportMatches(tabId: string, activeMatchOrdinal: number, matches: number) {
    for (const listener of findResultListeners) listener({ tabId, activeMatchOrdinal, matches });
  }

  function renderFindTab(tabId: string, props: { onAsk?: () => void } = {}) {
    const { row, root } = browserRoot();
    act(() => {
      root.render(
        <V1Boundary>
          <V1BrowserTab
            threadRef={ref}
            tabId={tabId}
            visible
            surfaces={[{ id: `browser:${tabId}`, kind: "preview", resourceId: tabId }]}
            {...props}
          />
        </V1Boundary>,
      );
    });
    return row;
  }

  it("opens Find bar on find action, searches forward/backward, displays match counts, and clears highlights on Escape", () => {
    const runtimeTabId = openTab("tab-find", "https://docs.example.test/");
    const onAsk = vi.fn();
    const container = renderFindTab("tab-find", { onAsk });

    // Ask button at right end has label "Ask" only and invokes onAsk with page info.
    const askBtn = container.querySelector<HTMLButtonElement>("[data-browser-ask]");
    expect(askBtn?.textContent?.trim()).toBe("Ask");
    act(() => {
      askBtn?.click();
    });
    expect(onAsk).toHaveBeenCalledWith({ url: "https://docs.example.test/", title: "" });

    // Dispatch Cmd+F preview action -> find bar opens and focuses input.
    expect(container.querySelector("[data-browser-find-bar]")).toBeNull();
    act(() => {
      dispatchPreviewAction("find");
    });
    const input = container.querySelector<HTMLInputElement>("[data-browser-find-input]");
    expect(input).not.toBeNull();
    expect(document.activeElement).toBe(input);

    // Typing triggers findInPage with newSession: true, forward: true.
    act(() => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(input, "cursor");
      input?.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(bridgeCalls).toContainEqual([
      "findInPage",
      { tabId: runtimeTabId, text: "cursor", forward: true, newSession: true },
    ]);

    // Host reports 5 matches at ordinal 1 -> renders "1 / 5".
    act(() => {
      reportMatches(runtimeTabId, 1, 5);
    });
    expect(container.querySelector("[data-browser-find-count]")?.textContent).toBe("1 / 5");

    // Enter steps forward; Shift+Enter steps backward.
    act(() => {
      input?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
      input?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", shiftKey: true, bubbles: true }));
    });
    expect(bridgeCalls).toContainEqual([
      "findInPage",
      { tabId: runtimeTabId, text: "cursor", forward: true, newSession: false },
    ]);
    expect(bridgeCalls).toContainEqual([
      "findInPage",
      { tabId: runtimeTabId, text: "cursor", forward: false, newSession: false },
    ]);

    // Escape closes the find bar and calls stopFindInPage.
    act(() => {
      input?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(container.querySelector("[data-browser-find-bar]")).toBeNull();
    expect(bridgeCalls).toContainEqual(["stopFindInPage", runtimeTabId]);
  });

  it("re-runs findInPage on reopen with retained query, closes on Escape from buttons, restores webview focus, and localizes copy", () => {
    const runtimeTabId = openTab("tab-find-ux", "https://docs.example.test/");

    const webview = document.createElement("webview");
    webview.setAttribute("data-preview-tab", runtimeTabId);
    webview.tabIndex = -1;
    const focusSpy = vi.spyOn(webview, "focus");
    document.body.append(webview);
    cleanups.push(() => webview.remove());

    const container = renderFindTab("tab-find-ux");

    // Open and enter a query.
    act(() => {
      dispatchPreviewAction("find");
    });
    const findBar = container.querySelector<HTMLElement>("[data-browser-find-bar]")!;
    const input = container.querySelector<HTMLInputElement>("[data-browser-find-input]")!;
    expect(input.className).toContain("focus-visible:ring-2");
    expect(findBar.className).not.toContain("border ");

    act(() => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(input, "needle");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });

    // Zero matches displays localized "No matches".
    act(() => {
      reportMatches(runtimeTabId, 0, 0);
    });
    expect(container.querySelector("[data-browser-find-count]")?.textContent).toBe("No matches");

    // Pressing Escape while focus is on the Next button closes the bar and returns focus to <webview>.
    const nextButton = findBar.querySelector<HTMLButtonElement>('button[aria-label="Next match"]')!;
    nextButton.focus();
    act(() => {
      nextButton.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(container.querySelector("[data-browser-find-bar]")).toBeNull();
    expect(focusSpy).toHaveBeenCalledTimes(1);

    // Reopening with retained query immediately re-runs findInPage to restore highlights & count.
    bridgeCalls.length = 0;
    act(() => {
      dispatchPreviewAction("find");
    });
    expect(bridgeCalls).toContainEqual([
      "findInPage",
      { tabId: runtimeTabId, text: "needle", forward: true, newSession: true },
    ]);

    // Switching to Korean localizes labels and no-matches text.
    act(() => {
      setWebLocaleForTest("ko");
      reportMatches(runtimeTabId, 0, 0);
    });
    expect(container.querySelector("[data-browser-find-bar]")?.getAttribute("aria-label")).toBe("페이지에서 찾기");
    expect(container.querySelector("[data-browser-find-count]")?.textContent).toBe("일치 없음");
  });
});

function tabState(tabId: string, overrides: Partial<DesktopPreviewTabState> = {}): DesktopPreviewTabState {
  return {
    tabId,
    webContentsId: 42,
    navStatus: { kind: "Idle" },
    canGoBack: false,
    canGoForward: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller: "none",
    capturing: false,
    unresponsive: false,
    updatedAt: new Date().toISOString(),
    ...overrides,
  };
}

function emitState(state: DesktopPreviewTabState, tabId = state.tabId) {
  for (const listener of stateListeners) listener(tabId, state);
}

function browserClient(getSnapshot: () => unknown) {
  return {
    getSnapshot,
    subscribe: () => () => undefined,
    subscribeAgentCursor: () => () => undefined,
    subscribeBrowserOwners: () => () => undefined,
    setDocumentHidden: () => undefined,
    watchSettings: () => () => undefined,
  };
}

function idleClient(extraCards: Record<string, unknown> = {}) {
  const snapshot = { state: { cards: { [THREAD]: { status: "idle", archivedAt: null }, ...extraCards } } };
  return browserClient(() => snapshot);
}

function renderHost(root: ReturnType<typeof createRoot>, client: { getSnapshot(): unknown }) {
  return act(async () => root.render(
    <HostProvider value={{ client: client as never, now: () => new Date(), desktop: true, build: null }}>
      <V1Boundary><Goat2BrowserHost /></V1Boundary>
    </HostProvider>,
  ));
}

async function mountAgentTabs(initial: "running" | "idle") {
  const card = (status: "running" | "idle", archivedAt: string | null) =>
    ({ status, activeRunId: status === "running" ? "run" : undefined, archivedAt });
  let snapshot = { state: { cards: { [THREAD]: card(initial, null) } } };
  const subscribers = new Set<() => void>();
  const client = {
    ...browserClient(() => snapshot),
    subscribe(fn: () => void) {
      subscribers.add(fn);
      return () => subscribers.delete(fn);
    },
  };
  const { root } = browserRoot();
  await renderHost(root, client);
  return (archivedAt: string | null) => act(async () => {
    snapshot = { state: { cards: { [THREAD]: card("idle", archivedAt) } } };
    for (const fn of subscribers) fn();
  });
}

function openAgentTabs(ids: string[]) {
  return act(async () => {
    const key = ref.environmentId + ":" + ref.threadId;
    for (const tabId of ids) {
      for (const listener of agentListeners) {
        listener({ action: "open", threadKey: key, tabId, url: "https://example.test/" });
      }
    }
  });
}

const guestRect = () => ({ x: 0, y: 0, width: 600, height: 400 });

function installScrollGuest(guest: Element, webContentsId: number) {
  Object.assign(guest, {
    getWebContentsId: () => webContentsId,
    executeJavaScript: vi.fn(async (code: string) => {
      if (code.startsWith("({ scrollLeft:")) return { scrollLeft: 0, scrollTop: 0 };
      const match = code.match(/window\.scrollTo\((\d+), (\d+)\)/);
      return match ? { scrollLeft: Number(match[1]), scrollTop: Number(match[2]) } : undefined;
    }),
  });
}

function advanceTime(ms: number) {
  return act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

describe("Browser profileId wiring across previewStateStore, V1ThreadRightPanel, and Goat2BrowserHost", () => {
  it.each([10, 14])("keeps the soft cap of most recently used guests out of %i after the request grace period", async (count) => {
    vi.useFakeTimers();
    const client = idleClient();
    const tabIds = Array.from({ length: count }, (_, index) => `cap-${String(index).padStart(2, "0")}`);
    for (const tabId of tabIds) {
      openGoat2BrowserTab(ref, tabId, `https://example.test/${tabId}`);
      useRightPanelStore.getState().openBrowser(ref, tabId);
    }
    const { row, root } = browserRoot(() => vi.useRealTimers());
    await renderHost(root, client);

    const leases: Array<ReturnType<typeof acquireBrowserSurface>> = [];
    for (const tabId of tabIds) {
      const runtime = goat2RuntimeTabId(ref, tabId);
      const lease = acquireBrowserSurface(runtime);
      leases.push(lease);
      await act(async () => {
        lease.present(guestRect(), true, 0, 30);
        lease.present(guestRect(), false, 0, 30);
      });
    }
    cleanups.push(() => { for (const lease of leases) lease.release(); });
    expect(row.querySelectorAll("webview")).toHaveLength(count);

    for (const [index, tabId] of tabIds.entries()) {
      const runtime = goat2RuntimeTabId(ref, tabId);
      const guest = [...row.querySelectorAll("webview")].find((element) => element.getAttribute("data-preview-tab") === runtime)!;
      installScrollGuest(guest, index + 1);
      await act(async () => {
        guest.dispatchEvent(new Event("dom-ready"));
        emitState(tabState(runtime, { webContentsId: index + 1 }));
        await vi.advanceTimersByTimeAsync(1);
      });
    }

    await advanceTime(60_000);
    await vi.waitFor(() => expect(finishIdleByTab.size).toBe(count - DEFAULT_BROWSER_WARM_SOFT_CAP));
    const evicted = [...finishIdleByTab.keys()];
    expect(evicted.toSorted()).toEqual(tabIds.slice(0, count - DEFAULT_BROWSER_WARM_SOFT_CAP).map((tabId: string) => goat2RuntimeTabId(ref, tabId)).toSorted());
    await act(async () => {
      for (const finish of finishIdleByTab.values()) finish();
      await Promise.resolve();
    });
    await vi.waitFor(() => expect(row.querySelectorAll("webview")).toHaveLength(DEFAULT_BROWSER_WARM_SOFT_CAP));
    for (const runtime of evicted) {
      const tabId = tabIds.find((candidate) => goat2RuntimeTabId(ref, candidate) === runtime)!;
      expect([...row.querySelectorAll("webview")].some((element) => element.getAttribute("data-preview-tab") === runtime)).toBe(false);
      expect(readGoat2ThreadBrowser(ref).tabs[tabId]?.url).toBe(`https://example.test/${tabId}`);
    }
  });

  async function waitForCleanup() {
    await advanceTime(600_000);
    await vi.waitFor(() => expect(finishIdle).toBeTypeOf("function"));
  }

  function finishCleanup() {
    return act(async () => {
      finishIdle?.();
      await Promise.resolve();
    });
  }

  async function mountRaceGuest(overrides: Partial<DesktopPreviewTabState> = {}, guestRef = ref) {
    const now = Date.now();
    const client = idleClient({
      [threadKey(THREAD, { nodeId: "peer" })]: {
        status: "running", machine: { nodeId: "peer", name: "Peer" }, activeRunId: "run",
      },
    });
    const runtime = openTab("warm-race", "https://example.test/", guestRef);
    const { row, root } = browserRoot();
    if (guestRef !== ref) cleanups.push(() => { useRightPanelStore.getState().removeThread(guestRef); removeGoat2BrowserTabs(`${guestRef.environmentId}:${guestRef.threadId}`, ["warm-race"]); });
    await renderHost(root, client);
    let lease!: ReturnType<typeof acquireBrowserSurface>;
    await act(async () => {
      lease = acquireBrowserSurface(runtime);
      lease.present(guestRect(), true, 0, 30);
    });
    const guest = row.querySelector("webview")!;
    installScrollGuest(guest, 42);
    await act(async () => { guest.dispatchEvent(new Event("dom-ready")); await vi.advanceTimersByTimeAsync(0); });
    await act(async () => lease.present(guestRect(), false, 0, 30));
    const state = tabState(runtime, { updatedAt: new Date(now).toISOString(), ...overrides });
    await act(async () => emitState(state));
    cleanups.push(() => lease.release());
    bridgeCalls.length = 0;
    return { guest, lease, runtime, row, state };
  }

  it("does not hibernate a remote guest when its local id collision is idle", async () => {
    vi.useFakeTimers();
    cleanups.push(() => vi.useRealTimers());
    const remoteRef = scopeThreadRef(EnvironmentId.make("peer"), ThreadId.make(THREAD));
    await mountRaceGuest({}, remoteRef);
    await advanceTime(600_000);
    expect(finishIdle).toBeUndefined();
    expect(bridgeCalls.filter(([name]) => name === "reserveIdleTabClose")).toHaveLength(0);
  });

  it("recreates a mounted guest when a finish becomes stale before completion", async () => {
    vi.useFakeTimers();
    const { guest, lease, row } = await mountRaceGuest();
    await waitForCleanup();
    await act(async () => lease.present(guestRect(), true, 0, 30));
    await finishCleanup();
    await vi.waitFor(() => expect(bridgeCalls.filter(([name]) => name === "createTab").length).toBeGreaterThan(0));
    expect(row.querySelector("webview")).not.toBe(guest);
    expect(row.querySelector("webview")).not.toBeNull();
    expect(readGoat2ThreadBrowser(ref).tabs["warm-race"]).toBeDefined();
  });

  it("commits hibernation when desktop publishes the closed state before finish resolves", async () => {
    vi.useFakeTimers();
    const { row } = await mountRaceGuest();
    closedStateForFinish = tabState("unused", { webContentsId: null });
    await waitForCleanup();
    await finishCleanup();
    await vi.waitFor(() => expect(row.querySelector("webview")).toBeNull());
    await advanceTime(100);
    expect(bridgeCalls.filter(([name]) => name === "createTab")).toHaveLength(0);
    expect(bridgeCalls.filter(([name]) => name === "closeTab")).toHaveLength(0);
    expect(readGoat2ThreadBrowser(ref).tabs["warm-race"]).toBeDefined();
  });

  it("preserves zoom, mute and color scheme across hibernation and later remount", async () => {
    vi.useFakeTimers();
    const { row, lease } = await mountRaceGuest({ zoomFactor: 1.75, audioMuted: true, colorScheme: "dark" });
    replyBeforeClosedState = true;
    closedStateForFinish = tabState("unused", { webContentsId: null });
    await waitForCleanup();
    await finishCleanup();
    await vi.waitFor(() => expect(row.querySelector("webview")).toBeNull());
    await advanceTime(100);
    expect(bridgeCalls.filter(([name]) => name === "createTab" || name === "closeTab")).toHaveLength(0);
    await act(async () => lease.present(guestRect(), true, 0, 30));
    await vi.waitFor(() => expect(bridgeCalls.some(([name, , defaults]) => name === "createTab" &&
      (defaults as { zoomFactor?: number }).zoomFactor === 1.75 &&
      (defaults as { colorScheme?: string }).colorScheme === "dark")).toBe(true));
    await vi.waitFor(() => expect(bridgeCalls).toContainEqual(["setAudioMuted", goat2RuntimeTabId(ref, "warm-race"), true]));
    expect(row.querySelector("webview")).not.toBeNull();
  });

  it("forgets hibernated defaults when the browser surface is closed", async () => {
    vi.useFakeTimers();
    const { lease } = await mountRaceGuest({ zoomFactor: 1.75, audioMuted: true, colorScheme: "dark" });
    await waitForCleanup();
    await act(async () => { finishIdle?.(); await Promise.resolve(); await vi.advanceTimersByTimeAsync(100); });
    await act(async () => { useRightPanelStore.getState().closeSurface(ref, "browser:warm-race"); });
    await act(async () => {
      openGoat2BrowserTab(ref, "warm-race", "https://example.test/");
      useRightPanelStore.getState().openBrowser(ref, "warm-race");
      lease.present(guestRect(), true, 0, 30);
    });
    await vi.waitFor(() => expect(bridgeCalls.some(([name, , defaults]) => name === "createTab" &&
      (defaults as { zoomFactor?: number }).zoomFactor === 1 &&
      (defaults as { colorScheme?: string }).colorScheme === "system")).toBe(true));
    expect(bridgeCalls.some(([name]) => name === "setAudioMuted")).toBe(false);
  });

  it("restores the evicted guest URL and document scroll after remount", async () => {
    vi.useFakeTimers();
    const { guest, lease, row } = await mountRaceGuest();
    Object.assign(guest, {
      executeJavaScript: vi.fn(async (code: string) => code.startsWith("({ scrollLeft:") ? { scrollLeft: 18, scrollTop: 42 } : undefined),
    });
    await waitForCleanup();
    await finishCleanup();
    await vi.waitFor(() => expect(row.querySelector("webview")).toBeNull());

    await act(async () => lease.present(guestRect(), true, 0, 30));
    await vi.waitFor(() => expect(row.querySelector("webview")).not.toBeNull());
    const restored = row.querySelector("webview")!;
    const executeJavaScript = vi.fn(async (code: string) => {
      const match = code.match(/window\.scrollTo\((\d+), (\d+)\)/);
      return match ? { scrollLeft: Number(match[1]), scrollTop: Number(match[2]) } : undefined;
    });
    Object.assign(restored, { getWebContentsId: () => 43, executeJavaScript });
    expect(executeJavaScript.mock.calls.some(([code]) => code.includes("window.scrollTo(18, 42)"))).toBe(false);
    await act(async () => { restored.dispatchEvent(new Event("dom-ready")); await vi.advanceTimersByTimeAsync(0); });
    await vi.waitFor(() => expect(executeJavaScript.mock.calls.some(([code]) => code.includes("window.scrollTo(18, 42)"))).toBe(true));
    expect(restored.getAttribute("src")).toBe("https://example.test/");
  });

  it("does not hibernate a guest while its download is progressing", async () => {
    vi.useFakeTimers();
    const { guest, row } = await mountRaceGuest({ downloading: true });
    await advanceTime(600_000);
    expect(finishIdle).toBeUndefined();
    expect(row.querySelector("webview")).toBe(guest);
  });

  it("keeps the guest live when document scroll capture fails", async () => {
    vi.useFakeTimers();
    const { guest, row } = await mountRaceGuest();
    Object.assign(guest, { executeJavaScript: vi.fn(async () => { throw new Error("guest unavailable"); }) });
    await advanceTime(600_000);
    expect(finishIdle).toBeUndefined();
    expect(row.querySelector("webview")).toBe(guest);
  });

  it("cancels hibernation when a real capture starts during mounted cleanup", async () => {
    vi.useFakeTimers();
    const recording = await import("./browserRecording");
    let releaseStop!: () => void;
    const stop = vi.spyOn(recording, "stopBrowserRecording").mockImplementationOnce(() => new Promise<null>((resolve) => { releaseStop = () => resolve(null); }));
    const { guest, row, runtime, state } = await mountRaceGuest();
    await advanceTime(600_000);
    await vi.waitFor(() => expect(stop).toHaveBeenCalledWith(runtime));
    await act(async () => emitState({ ...state, capturing: true }));
    releaseStop();
    await vi.waitFor(() => expect(bridgeCalls.some(([name]) => name === "cancelIdleTabClose")).toBe(true));
    expect(finishIdle).toBeUndefined();
    expect(row.querySelector("webview")).toBe(guest);
  });
  it("closes only unprotected background agent tabs after a verified finish", async () => {
    const publishIdle = await mountAgentTabs("running");
    const protectedIds = ["agent-visible", "agent-human", "agent-pip", "agent-capture", "agent-unknown"];
    await openAgentTabs(["agent-clean", ...protectedIds]);
    expect(readGoat2ThreadBrowser(ref).tabs["agent-clean"]).toBeDefined();
    const runtime = goat2RuntimeTabId(ref, "agent-clean");
    await act(async () => emitState(tabState(runtime)));
    await act(async () => {
      for (const tabId of protectedIds.filter((id) => id !== "agent-unknown")) {
        const id = goat2RuntimeTabId(ref, tabId);
        emitState(tabState(id, {
          pictureInPicture: tabId === "agent-pip",
          controller: tabId === "agent-human" ? "human" : "none",
          capturing: tabId === "agent-capture",
        }));
      }
      const visible = acquireBrowserSurface(goat2RuntimeTabId(ref, "agent-visible"));
      visible.present({ x: 0, y: 0, width: 10, height: 10 }, true);
      cleanups.push(() => visible.release());
    });
    await publishIdle(null);
    expect(readGoat2ThreadBrowser(ref).tabs["agent-clean"]).toBeUndefined();
    for (const id of protectedIds) expect(readGoat2ThreadBrowser(ref).tabs[id]).toBeDefined();
  });
  it("closes unprotected background agent tabs when an idle thread is archived via host subscription", async () => {
    const publishIdle = await mountAgentTabs("idle");
    await openAgentTabs(["agent-archived"]);
    const runtime = goat2RuntimeTabId(ref, "agent-archived");
    await act(async () => emitState(tabState(runtime)));
    // Non-transition host notification keeps the tab open.
    await publishIdle(null);
    expect(readGoat2ThreadBrowser(ref).tabs["agent-archived"]).toBeDefined();
    // Archiving transitions archivedAt null -> timestamp and closes the background agent tab.
    await publishIdle(new Date().toISOString());
    expect(readGoat2ThreadBrowser(ref).tabs["agent-archived"]).toBeUndefined();
  });
  it("preserves remote environmentId on agent browser sessions so colliding local threads never show or stop them", async () => {
    const snapshot = { state: { cards: { [THREAD]: { id: THREAD, title: "Local colliding", status: "running", activeRunId: "run-local", archivedAt: null, fenced: null, machine: null } }, threads: {} } };
    const command = vi.fn().mockResolvedValue({ ok: true });
    const client = {
      ...browserClient(() => snapshot),
      watchThread: () => () => undefined,
      subscribeAgentCursorReset: () => () => undefined,
      command,
    };
    const { row, root } = browserRoot();
    await act(async () => root.render(
      <HostProvider value={{ client: client as never, now: () => new Date(), desktop: true, build: null }}>
        <V1Boundary>
          <Goat2BrowserHost />
          <PreviewSessionStack threadId={THREAD} onOpenThread={() => undefined} />
        </V1Boundary>
      </HostProvider>,
    ));
    const remoteThreadKey = `peer-remote:${THREAD}`;
    const runtime = JSON.stringify(["peer-remote", THREAD, null, "agent-colliding"]);
    cleanups.push(() => {
      useAgentBrowserSessions.getState().close(runtime);
      removeGoat2BrowserTabs(`${ref.environmentId}:${ref.threadId}`, ["agent-colliding"]);
    });
    await act(async () => {
      for (const listener of agentListeners) {
        listener({ action: "open", threadKey: remoteThreadKey, tabId: "agent-colliding", url: "https://remote-colliding.test/" });
      }
    });
    expect(useAgentBrowserSessions.getState().sessions[runtime]?.environmentId).toBe("peer-remote");
    expect(row.querySelector("article")).toBeNull();
    expect(command).not.toHaveBeenCalled();
  });
  it("retains the mounted webview until the reserved cleanup finishes", async () => {
    vi.useFakeTimers();
    const now = Date.now();
    const client = idleClient();
    const runtime = openTab("warm-test");
    const { row, root } = browserRoot(() => vi.useRealTimers());
    await renderHost(root, client);
    let lease!: ReturnType<typeof acquireBrowserSurface>;
    await act(async () => {
      lease = acquireBrowserSurface(runtime);
      lease.present(guestRect(), true, 0, 30);
    });
    const guest = row.querySelector("webview")!;
    Object.assign(guest, {
      getWebContentsId: () => 42,
      executeJavaScript: vi.fn(async (code: string) => code.startsWith("({ scrollLeft:") ? { scrollLeft: 0, scrollTop: 0 } : undefined),
    });
    await act(async () => { guest.dispatchEvent(new Event("dom-ready")); await vi.advanceTimersByTimeAsync(0); });
    expect(bridgeCalls).toContainEqual(["registerWebview", runtime, 42, false]);
    await act(async () => lease.present(guestRect(), false, 0, 30));
    const state = tabState(runtime, { updatedAt: new Date(now).toISOString() });
    await act(async () => emitState(state));
    expect(readGoat2ThreadBrowser(ref).desktopByTabId["warm-test"]).toMatchObject({ hasWebContents: true, captureKnown: true, responsivenessKnown: true });
    expect(useBrowserSurfaceStore.getState().byTabId[runtime]?.visible).toBe(false);
    expect(useBrowserSurfaceStore.getState().activityByTabId[runtime] ?? 0).toBe(0);
    expect(vi.getTimerCount()).toBeGreaterThan(0);
    expect(Date.parse(readGoat2ThreadBrowser(ref).desktopByTabId["warm-test"]!.updatedAt!)).toBeGreaterThanOrEqual(useBrowserSurfaceStore.getState().byTabId[runtime]!.updatedAt);
    await advanceTime(60_000);
    const deadline = useBrowserSurfaceStore.getState().byTabId[runtime]!.updatedAt + 600_000;
    await advanceTime(deadline - Date.now());
    expect(bridgeCalls.some(([name]) => name === "reserveIdleTabClose")).toBe(true);
    expect(row.querySelector("webview")).toBe(guest);
    await finishCleanup();
    expect(row.querySelector("webview")).toBeNull();
    expect(readGoat2ThreadBrowser(ref).tabs["warm-test"]).toBeDefined();
    await act(async () => lease.release());
    await act(async () => root.unmount());
    await advanceTime(0);
    expect(vi.getTimerCount()).toBe(0);
  });
  it("waits and retries a stalled guest, then replaces it if reload does not recover", async () => {
    vi.useFakeTimers();
    const runtime = openTab("stalled-tab");
    const { row, root } = browserRoot(() => vi.useRealTimers());
    await act(async () => root.render(<V1Boundary><Goat2BrowserHost /></V1Boundary>));
    const lease = acquireBrowserSurface(runtime);
    await act(async () => {
      lease.present(guestRect(), true, 0, 30);
      await Promise.resolve();
    });
    cleanups.push(() => lease.release());
    const guest = row.querySelector("webview")!;
    Object.assign(guest, { getWebContentsId: () => 42 });
    await act(async () => { guest.dispatchEvent(new Event("dom-ready")); });
    expect(bridgeCalls).toContainEqual(["registerWebview", runtime, 42, false]);
    const state = tabState(runtime, {
      navStatus: { kind: "Loading", url: "https://example.test/", title: "" },
      slowLoading: true,
    });
    await act(async () => {
      useBrowserSurfaceStore.setState(({ byTabId }) => ({
        byTabId: { ...byTabId, [runtime]: { ...byTabId[runtime]!, rect: guestRect(), visible: true } },
      }));
      emitState(state);
    });
    expect([...row.querySelectorAll("[data-preview-viewport]")].find((node) => node.getAttribute("data-preview-viewport") === runtime)?.getAttribute("data-preview-rendering")).toBe("active");
    expect(row.querySelector("[data-preview-slow-loading]")?.textContent).toContain("Still loading example.test…");
    expect(row.querySelector("webview")).toBe(guest);
    expect(row.querySelector("[data-preview-stall]")).toBeNull();
    const stop = [...row.querySelectorAll("button")].find((button) => button.textContent === "Stop loading");
    expect(stop).toBeDefined();
    await act(async () => stop!.click());
    expect(bridgeCalls).toContainEqual(["stopLoading", runtime]);
    await act(async () => emitState({ ...state, unresponsive: true }));
    expect(row.querySelector("[data-preview-slow-loading]")).toBeNull();
    expect(row.querySelector("[data-preview-stall]")?.textContent).toContain("Page not responding");
    expect(row.querySelector("[data-preview-stall]")?.getAttribute("role")).toBe("alert");
    const wait = [...row.querySelectorAll("button")].find((button) => button.textContent === "Wait");
    await act(async () => wait!.click());
    expect(row.querySelector("[data-preview-stall]")).toBeNull();
    expect(row.querySelector("webview")).toBe(guest);
    await advanceTime(29_999);
    expect(row.querySelector("[data-preview-stall]")).toBeNull();
    await advanceTime(1);
    expect(row.querySelector("[data-preview-stall]")).not.toBeNull();
    await act(async () => [...row.querySelectorAll("button")].find((button) => button.textContent === "Wait")!.click());
    Object.assign(guest, { getWebContentsId: () => 43 });
    await act(async () => { guest.dispatchEvent(new Event("dom-ready")); await Promise.resolve(); });
    expect(bridgeCalls).toContainEqual(["registerWebview", runtime, 43, false]);
    await act(async () => emitState({ ...state, webContentsId: 43, unresponsive: true }));
    expect(row.querySelector("[data-preview-stall]")).not.toBeNull();
    const reload = [...row.querySelectorAll("button")].find((button) => button.textContent === "Reload page");
    expect(reload).toBeDefined();
    await act(async () => reload!.click());
    expect(bridgeCalls).toContainEqual(["refresh", runtime]);
    expect(row.querySelector("webview")).toBe(guest);
    await advanceTime(5_000);
    expect(row.querySelector("webview")).not.toBe(guest);
  });
  it("observes desktop capture state for a shown tab even after its hosted webview is removed", async () => {
    const runtime = openTab("persistent-tab");
    const { root } = browserRoot();
    await act(async () => root.render(<V1Boundary><Goat2BrowserHost /></V1Boundary>));
    expect(stateListeners.size).toBeGreaterThan(0);
    const lease = acquireBrowserSurface(runtime);
    await act(async () => lease.present(guestRect(), true, 0, 30));
    await act(async () => lease.release());
    await act(async () => emitState(tabState(runtime, { capturing: true })));
    expect(readGoat2ThreadBrowser(ref).desktopByTabId["persistent-tab"]?.capturing).toBe(true);
  });
  it("stores profileId on new browser tabs and passes it through Goat2BrowserHost with pictureInPicture disabled", async () => {
    openGoat2BrowserTab(ref, "tab-work", "https://work.example.test/", undefined, "work-profile");
    useRightPanelStore.getState().openBrowser(ref, "tab-work");
    const runtimeTabId = goat2RuntimeTabId(ref, "tab-work");

    const { row, root } = browserRoot();

    await act(async () => {
      root.render(
        <V1Boundary>
          <Goat2BrowserHost />
          <V1ThreadRightPanel threadId={THREAD} cwd="/tmp/profile" container={row} />
        </V1Boundary>,
      );
      await Promise.resolve();
    });

    // Present the surface as visible (jsdom has zero-size layout boxes by default) so Goat2BrowserHost mounts the guest.
    const lease = acquireBrowserSurface(runtimeTabId);
    await act(async () => {
      lease.present(guestRect(), true, 0, 30);
      await Promise.resolve();
      await Promise.resolve();
    });
    cleanups.push(() => lease.release());

    expect(readGoat2ThreadBrowser(ref).tabs["tab-work"]?.profileId).toBe("work-profile");
    expect(bridgeCalls).toContainEqual(["getPreviewConfig", ref.environmentId, "work-profile"]);
    const webview = row.querySelector<HTMLElement>("webview");
    expect(webview?.getAttribute("partition")).toBe("persist:goat2-profile-work-profile");

    // Verify top tab strip stays clean (no PiP or Spaces buttons in top tabbar).
    const tabbar = row.querySelector("[data-right-panel-tabbar]");
    expect(tabbar?.querySelector("[data-spaces-chip]")).toBeNull();
    expect(tabbar?.querySelector('[aria-label*="floating"]')).toBeNull();

    // Verify openGoat2BrowserTab preserves profileId when a blank profile tab navigates to its first URL.
    openGoat2BrowserTab(ref, "tab-profile-blank", null, undefined, "personal-profile");
    openGoat2BrowserTab(ref, "tab-profile-blank", "https://personal.example.test/");
    expect(readGoat2ThreadBrowser(ref).tabs["tab-profile-blank"]?.profileId).toBe("personal-profile");
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).isOpen).toBe(true);
  });

  it("maps Electron webview findInPage findNext=true for newSession and findNext=false for stepping", async () => {
    const webview = document.createElement("webview") as HTMLElement & {
      findInPage?: (text: string, opts?: { forward?: boolean; findNext?: boolean }) => number;
    };
    const calls: Array<[string, { forward?: boolean; findNext?: boolean } | undefined]> = [];
    webview.setAttribute("data-preview-tab", "runtime-webview-find");
    webview.findInPage = (text, opts) => {
      calls.push([text, opts]);
      return calls.length;
    };
    document.body.append(webview);
    cleanups.push(() => webview.remove());

    for (const options of [
      { forward: true, newSession: true },
      { forward: true, newSession: false },
      { forward: false, newSession: false },
    ]) {
      await runBrowserFindInPage(null, "runtime-webview-find", { text: "cursor", ...options });
    }

    expect(calls).toEqual([
      ["cursor", { forward: true, findNext: true }],
      ["cursor", { forward: true, findNext: false }],
      ["cursor", { forward: false, findNext: false }],
    ]);
  });
});
