// @vitest-environment jsdom
import type { DesktopPreviewFindResult } from "@goat2/contracts";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { threadKey } from "../../../../host/threadIdentity.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
if (!Element.prototype.scrollTo) Element.prototype.scrollTo = () => undefined;

const findResultListeners = new Set<(event: DesktopPreviewFindResult) => void>();
const stateListeners = new Set<(tabId: string, state: never) => void>();
const agentListeners = new Set<(event: never) => void>();
const bridgeCalls: Array<[string, ...unknown[]]> = [];
let finishIdle: (() => void) | undefined;
const finishIdleByTab = new Map<string, () => void>();
let emitClosedStateOnFinish = false;
let replyBeforeClosedState = false;
let closedStateForFinish: unknown;

const recordCall =
  (name: string) =>
  async (...args: unknown[]) => {
    bridgeCalls.push([name, ...args]);
  };

const fakePreview = Object.freeze({
  setForwardedShortcuts: recordCall("setForwardedShortcuts"),
  createTab: recordCall("createTab"),
  closeTab: recordCall("closeTab"),
  reserveIdleTabClose: async (...args: unknown[]) => { bridgeCalls.push(["reserveIdleTabClose", ...args]); return "reserve"; },
  beginIdleTabCleanup: async () => true,
  requestIdleTabCloseCancel: recordCall("requestIdleTabCloseCancel"),
  cancelIdleTabClose: recordCall("cancelIdleTabClose"),
  finishIdleTabClose: async (tabId) => new Promise<boolean>((resolve) => { const finish = () => {
    const emitClosed = () => {
      if (emitClosedStateOnFinish) for (const listener of stateListeners) listener(tabId, closedStateForFinish as never);
    };
    if (!replyBeforeClosedState) emitClosed();
    resolve(true);
    if (replyBeforeClosedState) setTimeout(emitClosed, 0);
  }; finishIdle = finish; finishIdleByTab.set(tabId, finish); }),
  registerWebview: recordCall("registerWebview"),
  navigate: recordCall("navigate"),
  goBack: recordCall("goBack"),
  goForward: recordCall("goForward"),
  refresh: recordCall("refresh"),
  stopLoading: recordCall("stopLoading"),
  zoomIn: recordCall("zoomIn"),
  zoomOut: recordCall("zoomOut"),
  resetZoom: recordCall("resetZoom"),
  setZoomFactor: recordCall("setZoomFactor"),
  hardReload: recordCall("hardReload"),
  setAudioMuted: recordCall("setAudioMuted"),
  openDevTools: recordCall("openDevTools"),
  getPreviewConfig: async (environmentId: string, profileId?: string) => {
    bridgeCalls.push(["getPreviewConfig", environmentId, profileId]);
    return {
      partition: profileId ? `persist:goat2-profile-${profileId}` : "persist:goat2-browser",
      webPreferences: "sandbox=yes",
    };
  },
  onStateChange: (listener: (tabId: string, state: never) => void) => { stateListeners.add(listener); return () => stateListeners.delete(listener); },
  onOpenLink: () => () => undefined,
  onAgentTab: (listener: (event: never) => void) => { agentListeners.add(listener); return () => agentListeners.delete(listener); },
  findInPage: recordCall("findInPage"),
  stopFindInPage: recordCall("stopFindInPage"),
  onFindResult: (listener: (event: DesktopPreviewFindResult) => void) => {
    findResultListeners.add(listener);
    return () => {
      findResultListeners.delete(listener);
    };
  },
  captureScreenshot: recordCall("captureScreenshot"),
  revealArtifact: recordCall("revealArtifact"),
  copyArtifactToClipboard: recordCall("copyArtifactToClipboard"),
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

const { setWebLocaleForTest } = await import("../../../../i18n");
const { acquireBrowserSurface, useBrowserSurfaceStore } = await import("../../../browser/browserSurfaceStore");
const { dispatchPreviewAction } = await import("../../../components/preview/previewActionBus");
const { selectThreadRightPanelState, useRightPanelStore } = await import("../../../rightPanelStore");
const { V1Boundary } = await import("../../V1Boundary");
const {
  openGoat2BrowserTab,
  readGoat2ThreadBrowser,
  removeGoat2BrowserTabs,
} = await import("../../previewStateStore");
const { rightPanelThreadRef, V1ThreadRightPanel } = await import("../rightPanel/V1ThreadRightPanel");
const { Goat2BrowserHost, goat2RuntimeTabId } = await import("./Goat2BrowserHost");
const { DEFAULT_BROWSER_WARM_SOFT_CAP } = await import("./browserWarmSet");
const { HostProvider } = await import("../../../../host/HostProvider");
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
  emitClosedStateOnFinish = false;
  replyBeforeClosedState = false;
  closedStateForFinish = undefined;
  findResultListeners.clear();
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

describe("V1BrowserTab Cmd+F Find and Ask button", () => {
  it("opens Find bar on find action, searches forward/backward, displays match counts, and clears highlights on Escape", () => {
    openGoat2BrowserTab(ref, "tab-find", "https://docs.example.test/");
    useRightPanelStore.getState().openBrowser(ref, "tab-find");
    const runtimeTabId = goat2RuntimeTabId(ref, "tab-find");

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    const onAsk = vi.fn();
    act(() => {
      root.render(
        <V1Boundary>
          <V1BrowserTab
            threadRef={ref}
            tabId="tab-find"
            visible
            surfaces={[{ id: "browser:tab-find", kind: "preview", resourceId: "tab-find" }]}
            onAsk={onAsk}
          />
        </V1Boundary>,
      );
    });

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
      for (const listener of findResultListeners) {
        listener({ tabId: runtimeTabId, activeMatchOrdinal: 1, matches: 5 });
      }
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
    openGoat2BrowserTab(ref, "tab-find-ux", "https://docs.example.test/");
    useRightPanelStore.getState().openBrowser(ref, "tab-find-ux");
    const runtimeTabId = goat2RuntimeTabId(ref, "tab-find-ux");

    const webview = document.createElement("webview");
    webview.setAttribute("data-preview-tab", runtimeTabId);
    webview.tabIndex = -1;
    const focusSpy = vi.spyOn(webview, "focus");
    document.body.append(webview);
    cleanups.push(() => webview.remove());

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    act(() => {
      root.render(
        <V1Boundary>
          <V1BrowserTab
            threadRef={ref}
            tabId="tab-find-ux"
            visible
            surfaces={[{ id: "browser:tab-find-ux", kind: "preview", resourceId: "tab-find-ux" }]}
          />
        </V1Boundary>,
      );
    });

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
      for (const listener of findResultListeners) {
        listener({ tabId: runtimeTabId, activeMatchOrdinal: 0, matches: 0 });
      }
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
      for (const listener of findResultListeners) {
        listener({ tabId: runtimeTabId, activeMatchOrdinal: 0, matches: 0 });
      }
    });
    expect(container.querySelector("[data-browser-find-bar]")?.getAttribute("aria-label")).toBe("페이지에서 찾기");
    expect(container.querySelector("[data-browser-find-count]")?.textContent).toBe("일치 없음");
  });
});

describe("Browser profileId wiring across previewStateStore, V1ThreadRightPanel, and Goat2BrowserHost", () => {
  it.each([10, 14])("keeps the soft cap of most recently used guests out of %i after the request grace period", async (count) => {
    vi.useFakeTimers();
    const snapshot = { state: { cards: { [THREAD]: { status: "idle", archivedAt: null } } } };
    const client = {
      getSnapshot: () => snapshot,
      subscribe: () => () => undefined,
      subscribeAgentCursor: () => () => undefined, subscribeBrowserOwners: () => () => undefined,
      setDocumentHidden: () => undefined,
      watchSettings: () => () => undefined,
    };
    const tabIds = Array.from({ length: count }, (_, index) => `cap-${String(index).padStart(2, "0")}`);
    for (const tabId of tabIds) {
      openGoat2BrowserTab(ref, tabId, `https://example.test/${tabId}`);
      useRightPanelStore.getState().openBrowser(ref, tabId);
    }
    const row = document.createElement("div");
    document.body.append(row);
    const root = createRoot(row);
    cleanups.push(() => { act(() => root.unmount()); row.remove(); vi.useRealTimers(); });
    await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: true, build: null }}><V1Boundary><Goat2BrowserHost /></V1Boundary></HostProvider>));

    const leases: Array<ReturnType<typeof acquireBrowserSurface>> = [];
    for (const tabId of tabIds) {
      const runtime = goat2RuntimeTabId(ref, tabId);
      const lease = acquireBrowserSurface(runtime);
      leases.push(lease);
      await act(async () => {
        lease.present({ x: 0, y: 0, width: 600, height: 400 }, true, 0, 30);
        lease.present({ x: 0, y: 0, width: 600, height: 400 }, false, 0, 30);
      });
    }
    cleanups.push(() => { for (const lease of leases) lease.release(); });
    expect(row.querySelectorAll("webview")).toHaveLength(count);

    for (const [index, tabId] of tabIds.entries()) {
      const runtime = goat2RuntimeTabId(ref, tabId);
      const guest = [...row.querySelectorAll("webview")].find((element) => element.getAttribute("data-preview-tab") === runtime)!;
      Object.assign(guest, {
        getWebContentsId: () => index + 1,
        executeJavaScript: vi.fn(async (code: string) => {
          if (code.startsWith("({ scrollLeft:")) return { scrollLeft: 0, scrollTop: 0 };
          const match = code.match(/window\.scrollTo\((\d+), (\d+)\)/);
          return match ? { scrollLeft: Number(match[1]), scrollTop: Number(match[2]) } : undefined;
        }),
      });
      await act(async () => {
        guest.dispatchEvent(new Event("dom-ready"));
        for (const listener of stateListeners) listener(runtime, {
          tabId: runtime,
          webContentsId: index + 1,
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
        } as never);
        await vi.advanceTimersByTimeAsync(1);
      });
    }

    await act(async () => { await vi.advanceTimersByTimeAsync(60_000); });
    await vi.waitFor(() => expect(finishIdleByTab.size).toBe(count - DEFAULT_BROWSER_WARM_SOFT_CAP));
    const evicted = [...finishIdleByTab.keys()];
    expect(evicted.toSorted()).toEqual(tabIds.slice(0, count - DEFAULT_BROWSER_WARM_SOFT_CAP).map((tabId) => goat2RuntimeTabId(ref, tabId)).toSorted());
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

  async function mountRaceGuest(overrides: Record<string, unknown> = {}, guestRef = ref) {
    const now = Date.now();
    const snapshot = { state: { cards: { [THREAD]: { status: "idle", archivedAt: null }, [threadKey(THREAD, { nodeId: "peer" })]: { status: "running", machine: { nodeId: "peer", name: "Peer" }, activeRunId: "run" } } } };
    const client = { getSnapshot: () => snapshot,
      subscribe: () => () => undefined, subscribeAgentCursor: () => () => undefined, subscribeBrowserOwners: () => () => undefined,
      setDocumentHidden: () => undefined, watchSettings: () => () => undefined };
    openGoat2BrowserTab(guestRef, "warm-race", "https://example.test/");
    useRightPanelStore.getState().openBrowser(guestRef, "warm-race");
    const runtime = goat2RuntimeTabId(guestRef, "warm-race");
    const row = document.createElement("div"); document.body.append(row);
    const root = createRoot(row);
    cleanups.push(() => { act(() => root.unmount()); row.remove(); });
    if (guestRef !== ref) cleanups.push(() => { useRightPanelStore.getState().removeThread(guestRef); removeGoat2BrowserTabs(`${guestRef.environmentId}:${guestRef.threadId}`, ["warm-race"]); });
    await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: true, build: null }}><V1Boundary><Goat2BrowserHost /></V1Boundary></HostProvider>));
    let lease!: ReturnType<typeof acquireBrowserSurface>;
    await act(async () => { lease = acquireBrowserSurface(runtime); lease.present({ x: 0, y: 0, width: 600, height: 400 }, true, 0, 30); });
    const guest = row.querySelector("webview")!;
    Object.assign(guest, {
      getWebContentsId: () => 42,
      executeJavaScript: vi.fn(async (code: string) => {
        if (code.startsWith("({ scrollLeft:")) return { scrollLeft: 0, scrollTop: 0 };
        const match = code.match(/window\.scrollTo\((\d+), (\d+)\)/);
        return match ? { scrollLeft: Number(match[1]), scrollTop: Number(match[2]) } : undefined;
      }),
    });
    await act(async () => { guest.dispatchEvent(new Event("dom-ready")); await vi.advanceTimersByTimeAsync(0); });
    await act(async () => { lease.present({ x: 0, y: 0, width: 600, height: 400 }, false, 0, 30); });
    const state = { tabId: runtime, webContentsId: 42, navStatus: { kind: "Idle" }, canGoBack: false, canGoForward: false,
      zoomFactor: 1, pictureInPicture: false, colorScheme: "system", audioMuted: false, audible: false,
      controller: "none", capturing: false, unresponsive: false, updatedAt: new Date(now).toISOString(), ...overrides };
    await act(async () => { for (const listener of stateListeners) listener(runtime, state as never); });
    cleanups.push(() => lease.release());
    bridgeCalls.length = 0;
    return { guest, lease, runtime, row, state };
  }

  it("does not hibernate a remote guest when its local id collision is idle", async () => {
    vi.useFakeTimers();
    cleanups.push(() => vi.useRealTimers());
    const remoteRef = scopeThreadRef(EnvironmentId.make("peer"), ThreadId.make(THREAD));
    await mountRaceGuest({}, remoteRef);
    await act(async () => { await vi.advanceTimersByTimeAsync(600_000); });
    expect(finishIdle).toBeUndefined();
    expect(bridgeCalls.filter(([name]) => name === "reserveIdleTabClose")).toHaveLength(0);
  });

  it("recreates a mounted guest when a finish becomes stale before completion", async () => {
    vi.useFakeTimers();
    const { guest, lease, row, runtime } = await mountRaceGuest();
    await act(async () => { await vi.advanceTimersByTimeAsync(600_000); });
    await vi.waitFor(() => expect(finishIdle).toBeTypeOf("function"));
    await act(async () => { lease.present({ x: 0, y: 0, width: 600, height: 400 }, true, 0, 30); });
    await act(async () => { finishIdle?.(); await Promise.resolve(); });
    await vi.waitFor(() => expect(bridgeCalls.filter(([name]) => name === "createTab").length).toBeGreaterThan(0));
    expect(row.querySelector("webview")).not.toBe(guest);
    expect(row.querySelector("webview")).not.toBeNull();
    expect(readGoat2ThreadBrowser(ref).tabs["warm-race"]).toBeDefined();
  });

  it("commits hibernation when desktop publishes the closed state before finish resolves", async () => {
    vi.useFakeTimers();
    const { row } = await mountRaceGuest();
    emitClosedStateOnFinish = true;
    closedStateForFinish = { tabId: "unused", webContentsId: null, navStatus: { kind: "Idle" }, canGoBack: false, canGoForward: false,
      zoomFactor: 1, pictureInPicture: false, colorScheme: "system", audioMuted: false, audible: false,
      controller: "none", capturing: false, unresponsive: false, updatedAt: new Date().toISOString() };
    await act(async () => { await vi.advanceTimersByTimeAsync(600_000); });
    await vi.waitFor(() => expect(finishIdle).toBeTypeOf("function"));
    await act(async () => { finishIdle?.(); await Promise.resolve(); });
    await vi.waitFor(() => expect(row.querySelector("webview")).toBeNull());
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(bridgeCalls.filter(([name]) => name === "createTab")).toHaveLength(0);
    expect(bridgeCalls.filter(([name]) => name === "closeTab")).toHaveLength(0);
    expect(readGoat2ThreadBrowser(ref).tabs["warm-race"]).toBeDefined();
  });

  it("preserves zoom, mute and color scheme across hibernation and later remount", async () => {
    vi.useFakeTimers();
    const { row, lease } = await mountRaceGuest({ zoomFactor: 1.75, audioMuted: true, colorScheme: "dark" });
    emitClosedStateOnFinish = true;
    replyBeforeClosedState = true;
    closedStateForFinish = { tabId: "unused", webContentsId: null, navStatus: { kind: "Idle" }, canGoBack: false, canGoForward: false,
      zoomFactor: 1, pictureInPicture: false, colorScheme: "system", audioMuted: false, audible: false,
      controller: "none", capturing: false, unresponsive: false, updatedAt: new Date().toISOString() };
    await act(async () => { await vi.advanceTimersByTimeAsync(600_000); });
    await vi.waitFor(() => expect(finishIdle).toBeTypeOf("function"));
    await act(async () => { finishIdle?.(); await Promise.resolve(); });
    await vi.waitFor(() => expect(row.querySelector("webview")).toBeNull());
    await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(bridgeCalls.filter(([name]) => name === "createTab" || name === "closeTab")).toHaveLength(0);
    await act(async () => { lease.present({ x: 0, y: 0, width: 600, height: 400 }, true, 0, 30); });
    await vi.waitFor(() => expect(bridgeCalls.some(([name, , defaults]) => name === "createTab" &&
      (defaults as { zoomFactor?: number }).zoomFactor === 1.75 &&
      (defaults as { colorScheme?: string }).colorScheme === "dark")).toBe(true));
    await vi.waitFor(() => expect(bridgeCalls).toContainEqual(["setAudioMuted", goat2RuntimeTabId(ref, "warm-race"), true]));
    expect(row.querySelector("webview")).not.toBeNull();
  });

  it("forgets hibernated defaults when the browser surface is closed", async () => {
    vi.useFakeTimers();
    const { lease } = await mountRaceGuest({ zoomFactor: 1.75, audioMuted: true, colorScheme: "dark" });
    await act(async () => { await vi.advanceTimersByTimeAsync(600_000); });
    await vi.waitFor(() => expect(finishIdle).toBeTypeOf("function"));
    await act(async () => { finishIdle?.(); await Promise.resolve(); await vi.advanceTimersByTimeAsync(100); });
    await act(async () => { useRightPanelStore.getState().closeSurface(ref, "browser:warm-race"); });
    await act(async () => {
      openGoat2BrowserTab(ref, "warm-race", "https://example.test/");
      useRightPanelStore.getState().openBrowser(ref, "warm-race");
      lease.present({ x: 0, y: 0, width: 600, height: 400 }, true, 0, 30);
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
    await act(async () => { await vi.advanceTimersByTimeAsync(600_000); });
    await vi.waitFor(() => expect(finishIdle).toBeTypeOf("function"));
    await act(async () => { finishIdle?.(); await Promise.resolve(); });
    await vi.waitFor(() => expect(row.querySelector("webview")).toBeNull());

    await act(async () => { lease.present({ x: 0, y: 0, width: 600, height: 400 }, true, 0, 30); });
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
    await act(async () => { await vi.advanceTimersByTimeAsync(600_000); });
    expect(finishIdle).toBeUndefined();
    expect(row.querySelector("webview")).toBe(guest);
  });

  it("keeps the guest live when document scroll capture fails", async () => {
    vi.useFakeTimers();
    const { guest, row } = await mountRaceGuest();
    Object.assign(guest, { executeJavaScript: vi.fn(async () => { throw new Error("guest unavailable"); }) });
    await act(async () => { await vi.advanceTimersByTimeAsync(600_000); });
    expect(finishIdle).toBeUndefined();
    expect(row.querySelector("webview")).toBe(guest);
  });

  it("cancels hibernation when a real capture starts during mounted cleanup", async () => {
    vi.useFakeTimers();
    const recording = await import("../../../browser/browserRecording");
    let releaseStop!: () => void;
    const stop = vi.spyOn(recording, "stopBrowserRecording").mockImplementationOnce(() => new Promise<null>((resolve) => { releaseStop = () => resolve(null); }));
    const { guest, row, runtime, state } = await mountRaceGuest();
    await act(async () => { await vi.advanceTimersByTimeAsync(600_000); });
    await vi.waitFor(() => expect(stop).toHaveBeenCalledWith(runtime));
    await act(async () => { for (const listener of stateListeners) listener(runtime, { ...state, capturing: true } as never); });
    releaseStop();
    await vi.waitFor(() => expect(bridgeCalls.some(([name]) => name === "cancelIdleTabClose")).toBe(true));
    expect(finishIdle).toBeUndefined();
    expect(row.querySelector("webview")).toBe(guest);
  });
  it("closes only unprotected background agent tabs after a verified finish", async () => {
    let snapshot = { state: { cards: { [THREAD]: { status: "running", activeRunId: "run", archivedAt: null } } } };
    const subscribers = new Set<() => void>();
    const client = { getSnapshot: () => snapshot, subscribe: (fn: () => void) => { subscribers.add(fn); return () => subscribers.delete(fn); },
      subscribeAgentCursor: () => () => undefined, subscribeBrowserOwners: () => () => undefined, setDocumentHidden: () => undefined, watchSettings: () => () => undefined };
    const row = document.createElement("div"); document.body.append(row); const root = createRoot(row);
    cleanups.push(() => { act(() => root.unmount()); row.remove(); });
    await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: true, build: null }}><V1Boundary><Goat2BrowserHost /></V1Boundary></HostProvider>));
    const protectedIds = ["agent-visible", "agent-human", "agent-pip", "agent-capture", "agent-unknown"];
    await act(async () => { for (const tabId of ["agent-clean", ...protectedIds]) for (const listener of agentListeners) listener({ action: "open", threadKey: `${ref.environmentId}:${ref.threadId}`, tabId, url: "https://example.test/" } as never); });
    expect(readGoat2ThreadBrowser(ref).tabs["agent-clean"]).toBeDefined();
    const runtime = goat2RuntimeTabId(ref, "agent-clean");
    await act(async () => { for (const listener of stateListeners) listener(runtime, { tabId: runtime, webContentsId: 42, navStatus: { kind: "Idle" }, canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false, colorScheme: "system", audioMuted: false, audible: false, controller: "none", capturing: false, unresponsive: false, updatedAt: new Date().toISOString() } as never); });
    await act(async () => {
      for (const tabId of protectedIds.filter((id) => id !== "agent-unknown")) {
        const id = goat2RuntimeTabId(ref, tabId);
        for (const listener of stateListeners) listener(id, { tabId: id, webContentsId: 42, navStatus: { kind: "Idle" }, canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: tabId === "agent-pip", colorScheme: "system", audioMuted: false, audible: false, controller: tabId === "agent-human" ? "human" : "none", capturing: tabId === "agent-capture", unresponsive: false, updatedAt: new Date().toISOString() } as never);
      }
      const visible = acquireBrowserSurface(goat2RuntimeTabId(ref, "agent-visible"));
      visible.present({ x: 0, y: 0, width: 10, height: 10 }, true);
      cleanups.push(() => visible.release());
    });
    await act(async () => { snapshot = { state: { cards: { [THREAD]: { status: "idle", activeRunId: undefined as never, archivedAt: null } } } }; for (const fn of subscribers) fn(); });
    expect(readGoat2ThreadBrowser(ref).tabs["agent-clean"]).toBeUndefined();
    for (const id of protectedIds) expect(readGoat2ThreadBrowser(ref).tabs[id]).toBeDefined();
  });
  it("closes unprotected background agent tabs when an idle thread is archived via host subscription", async () => {
    let snapshot = { state: { cards: { [THREAD]: { status: "idle", activeRunId: undefined as never, archivedAt: null as string | null } } } };
    const subscribers = new Set<() => void>();
    const client = { getSnapshot: () => snapshot, subscribe: (fn: () => void) => { subscribers.add(fn); return () => subscribers.delete(fn); },
      subscribeAgentCursor: () => () => undefined, subscribeBrowserOwners: () => () => undefined, setDocumentHidden: () => undefined, watchSettings: () => () => undefined };
    const row = document.createElement("div"); document.body.append(row); const root = createRoot(row);
    cleanups.push(() => { act(() => root.unmount()); row.remove(); });
    await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: true, build: null }}><V1Boundary><Goat2BrowserHost /></V1Boundary></HostProvider>));
    await act(async () => {
      for (const listener of agentListeners) {
        listener({ action: "open", threadKey: `${ref.environmentId}:${ref.threadId}`, tabId: "agent-archived", url: "https://example.test/" } as never);
      }
    });
    const runtime = goat2RuntimeTabId(ref, "agent-archived");
    await act(async () => {
      for (const listener of stateListeners) {
        listener(runtime, { tabId: runtime, webContentsId: 42, navStatus: { kind: "Idle" }, canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false, colorScheme: "system", audioMuted: false, audible: false, controller: "none", capturing: false, unresponsive: false, updatedAt: new Date().toISOString() } as never);
      }
    });
    // Non-transition host notification keeps the tab open.
    await act(async () => {
      snapshot = { state: { cards: { [THREAD]: { status: "idle", activeRunId: undefined as never, archivedAt: null } } } };
      for (const fn of subscribers) fn();
    });
    expect(readGoat2ThreadBrowser(ref).tabs["agent-archived"]).toBeDefined();
    // Archiving transitions archivedAt null -> timestamp and closes the background agent tab.
    await act(async () => {
      snapshot = { state: { cards: { [THREAD]: { status: "idle", activeRunId: undefined as never, archivedAt: new Date().toISOString() } } } };
      for (const fn of subscribers) fn();
    });
    expect(readGoat2ThreadBrowser(ref).tabs["agent-archived"]).toBeUndefined();
  });
  it("preserves remote environmentId on agent browser sessions so colliding local threads never show or stop them", async () => {
    const snapshot = { state: { cards: { [THREAD]: { id: THREAD, title: "Local colliding", status: "running", activeRunId: "run-local", archivedAt: null, fenced: null, machine: null } }, threads: {} } };
    const command = vi.fn().mockResolvedValue({ ok: true });
    const client = {
      getSnapshot: () => snapshot,
      subscribe: () => () => undefined,
      watchThread: () => () => undefined,
      subscribeAgentCursor: () => () => undefined, subscribeBrowserOwners: () => () => undefined,
      subscribeAgentCursorReset: () => () => undefined,
      setDocumentHidden: () => undefined,
      watchSettings: () => () => undefined,
      command,
    };
    const row = document.createElement("div"); document.body.append(row); const root = createRoot(row);
    cleanups.push(() => { act(() => root.unmount()); row.remove(); });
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
        listener({ action: "open", threadKey: remoteThreadKey, tabId: "agent-colliding", url: "https://remote-colliding.test/" } as never);
      }
    });
    expect(useAgentBrowserSessions.getState().sessions[runtime]?.environmentId).toBe("peer-remote");
    expect(row.querySelector("article")).toBeNull();
    expect(command).not.toHaveBeenCalled();
  });
  it("retains the mounted webview until the reserved cleanup finishes", async () => {
    vi.useFakeTimers();
    const now = Date.now();
    const snapshot = { state: { cards: { [THREAD]: { status: "idle", archivedAt: null } } } };
    const client = { getSnapshot: () => snapshot,
      subscribe: () => () => undefined, subscribeAgentCursor: () => () => undefined, subscribeBrowserOwners: () => () => undefined,
      setDocumentHidden: () => undefined, watchSettings: () => () => undefined };
    openGoat2BrowserTab(ref, "warm-test", "https://example.test/");
    useRightPanelStore.getState().openBrowser(ref, "warm-test");
    const runtime = goat2RuntimeTabId(ref, "warm-test");
    const row = document.createElement("div"); document.body.append(row);
    const root = createRoot(row);
    cleanups.push(() => { act(() => root.unmount()); row.remove(); vi.useRealTimers(); });
    await act(async () => root.render(<HostProvider value={{ client: client as never, now: () => new Date(), desktop: true, build: null }}><V1Boundary><Goat2BrowserHost /></V1Boundary></HostProvider>));
    let lease!: ReturnType<typeof acquireBrowserSurface>;
    await act(async () => { lease = acquireBrowserSurface(runtime); lease.present({ x: 0, y: 0, width: 600, height: 400 }, true, 0, 30); });
    const guest = row.querySelector("webview")!;
    Object.assign(guest, {
      getWebContentsId: () => 42,
      executeJavaScript: vi.fn(async (code: string) => code.startsWith("({ scrollLeft:") ? { scrollLeft: 0, scrollTop: 0 } : undefined),
    });
    await act(async () => { guest.dispatchEvent(new Event("dom-ready")); await vi.advanceTimersByTimeAsync(0); });
    expect(bridgeCalls).toContainEqual(["registerWebview", runtime, 42, false]);
    await act(async () => { lease.present({ x: 0, y: 0, width: 600, height: 400 }, false, 0, 30); });
    const state = { tabId: runtime, webContentsId: 42, navStatus: { kind: "Idle" }, canGoBack: false, canGoForward: false,
      zoomFactor: 1, pictureInPicture: false, colorScheme: "system", audioMuted: false, audible: false,
      controller: "none", capturing: false, unresponsive: false, updatedAt: new Date(now).toISOString() };
    await act(async () => { for (const listener of stateListeners) listener(runtime, state as never); });
    expect(readGoat2ThreadBrowser(ref).desktopByTabId["warm-test"]).toMatchObject({ hasWebContents: true, captureKnown: true, responsivenessKnown: true });
    expect(useBrowserSurfaceStore.getState().byTabId[runtime]?.visible).toBe(false);
    expect(useBrowserSurfaceStore.getState().activityByTabId[runtime] ?? 0).toBe(0);
    expect(vi.getTimerCount()).toBeGreaterThan(0);
    expect(Date.parse(readGoat2ThreadBrowser(ref).desktopByTabId["warm-test"]!.updatedAt!)).toBeGreaterThanOrEqual(useBrowserSurfaceStore.getState().byTabId[runtime]!.updatedAt);
    await act(async () => { await vi.advanceTimersByTimeAsync(60_000); });
    const deadline = useBrowserSurfaceStore.getState().byTabId[runtime]!.updatedAt + 600_000;
    await act(async () => { await vi.advanceTimersByTimeAsync(deadline - Date.now()); });
    expect(bridgeCalls.some(([name]) => name === "reserveIdleTabClose")).toBe(true);
    expect(row.querySelector("webview")).toBe(guest);
    await act(async () => { finishIdle?.(); await Promise.resolve(); });
    expect(row.querySelector("webview")).toBeNull();
    expect(readGoat2ThreadBrowser(ref).tabs["warm-test"]).toBeDefined();
    await act(async () => lease.release());
    await act(async () => root.unmount());
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    expect(vi.getTimerCount()).toBe(0);
  });
  it("waits and retries a stalled guest, then replaces it if reload does not recover", async () => {
    vi.useFakeTimers();
    openGoat2BrowserTab(ref, "stalled-tab", "https://example.test/");
    useRightPanelStore.getState().openBrowser(ref, "stalled-tab");
    const runtime = goat2RuntimeTabId(ref, "stalled-tab");
    const row = document.createElement("div"); document.body.append(row);
    const root = createRoot(row);
    cleanups.push(() => { act(() => root.unmount()); row.remove(); vi.useRealTimers(); });
    await act(async () => root.render(<V1Boundary><Goat2BrowserHost /></V1Boundary>));
    const lease = acquireBrowserSurface(runtime);
    await act(async () => { lease.present({ x: 0, y: 0, width: 600, height: 400 }, true, 0, 30); await Promise.resolve(); });
    cleanups.push(() => lease.release());
    const guest = row.querySelector("webview")!;
    Object.assign(guest, { getWebContentsId: () => 42 });
    await act(async () => { guest.dispatchEvent(new Event("dom-ready")); });
    expect(bridgeCalls).toContainEqual(["registerWebview", runtime, 42, false]);
    const state = { tabId: runtime, webContentsId: 42, navStatus: { kind: "Loading", url: "https://example.test/", title: "" }, canGoBack: false, canGoForward: false,
      zoomFactor: 1, pictureInPicture: false, colorScheme: "system", audioMuted: false, audible: false,
      controller: "none", capturing: false, unresponsive: false, slowLoading: true, updatedAt: new Date().toISOString() };
    await act(async () => { useBrowserSurfaceStore.setState((s) => ({ byTabId: { ...s.byTabId, [runtime]: { ...s.byTabId[runtime]!, rect: { x: 0, y: 0, width: 600, height: 400 }, visible: true } } })); for (const listener of stateListeners) listener(runtime, state as never); });
    expect([...row.querySelectorAll("[data-preview-viewport]")].find((node) => node.getAttribute("data-preview-viewport") === runtime)?.getAttribute("data-preview-rendering")).toBe("active");
    expect(row.querySelector("[data-preview-slow-loading]")?.textContent).toContain("Still loading example.test…");
    expect(row.querySelector("webview")).toBe(guest);
    expect(row.querySelector("[data-preview-stall]")).toBeNull();
    const stop = [...row.querySelectorAll("button")].find((button) => button.textContent === "Stop loading");
    expect(stop).toBeDefined();
    await act(async () => stop!.click());
    expect(bridgeCalls).toContainEqual(["stopLoading", runtime]);
    await act(async () => { for (const listener of stateListeners) listener(runtime, { ...state, unresponsive: true } as never); });
    expect(row.querySelector("[data-preview-slow-loading]")).toBeNull();
    expect(row.querySelector("[data-preview-stall]")?.textContent).toContain("Page not responding");
    expect(row.querySelector("[data-preview-stall]")?.getAttribute("role")).toBe("alert");
    const wait = [...row.querySelectorAll("button")].find((button) => button.textContent === "Wait");
    await act(async () => wait!.click());
    expect(row.querySelector("[data-preview-stall]")).toBeNull();
    expect(row.querySelector("webview")).toBe(guest);
    await act(async () => { await vi.advanceTimersByTimeAsync(29_999); });
    expect(row.querySelector("[data-preview-stall]")).toBeNull();
    await act(async () => { await vi.advanceTimersByTimeAsync(1); });
    expect(row.querySelector("[data-preview-stall]")).not.toBeNull();
    await act(async () => [...row.querySelectorAll("button")].find((button) => button.textContent === "Wait")!.click());
    Object.assign(guest, { getWebContentsId: () => 43 });
    await act(async () => { guest.dispatchEvent(new Event("dom-ready")); await Promise.resolve(); });
    expect(bridgeCalls).toContainEqual(["registerWebview", runtime, 43, false]);
    await act(async () => { for (const listener of stateListeners) listener(runtime, { ...state, webContentsId: 43, unresponsive: true } as never); });
    expect(row.querySelector("[data-preview-stall]")).not.toBeNull();
    const reload = [...row.querySelectorAll("button")].find((button) => button.textContent === "Reload page");
    expect(reload).toBeDefined();
    await act(async () => reload!.click());
    expect(bridgeCalls).toContainEqual(["refresh", runtime]);
    expect(row.querySelector("webview")).toBe(guest);
    await act(async () => { await vi.advanceTimersByTimeAsync(5_000); });
    expect(row.querySelector("webview")).not.toBe(guest);
  });
  it("observes desktop capture state for a shown tab even after its hosted webview is removed", async () => {
    openGoat2BrowserTab(ref, "persistent-tab", "https://example.test/");
    useRightPanelStore.getState().openBrowser(ref, "persistent-tab");
    const runtime = goat2RuntimeTabId(ref, "persistent-tab");
    const row = document.createElement("div"); document.body.append(row);
    const root = createRoot(row);
    cleanups.push(() => { act(() => root.unmount()); row.remove(); });
    await act(async () => root.render(<V1Boundary><Goat2BrowserHost /></V1Boundary>));
    expect(stateListeners.size).toBeGreaterThan(0);
    const lease = acquireBrowserSurface(runtime);
    await act(async () => lease.present({ x: 0, y: 0, width: 600, height: 400 }, true, 0, 30));
    await act(async () => lease.release());
    const state = { tabId: runtime, webContentsId: 42, navStatus: { kind: "Idle" }, canGoBack: false, canGoForward: false,
      zoomFactor: 1, pictureInPicture: false, colorScheme: "system", audioMuted: false, audible: false,
      controller: "none", capturing: true, unresponsive: false, updatedAt: new Date().toISOString() };
    await act(async () => { for (const listener of stateListeners) listener(runtime, state as never); });
    expect(readGoat2ThreadBrowser(ref).desktopByTabId["persistent-tab"]?.capturing).toBe(true);
  });
  it("stores profileId on new browser tabs and passes it through Goat2BrowserHost with pictureInPicture disabled", async () => {
    openGoat2BrowserTab(ref, "tab-work", "https://work.example.test/", undefined, "work-profile");
    useRightPanelStore.getState().openBrowser(ref, "tab-work");
    const runtimeTabId = goat2RuntimeTabId(ref, "tab-work");

    const row = document.createElement("div");
    document.body.append(row);
    const root = createRoot(row);
    cleanups.push(() => {
      act(() => root.unmount());
      row.remove();
    });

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
      lease.present({ x: 0, y: 0, width: 600, height: 400 }, true, 0, 30);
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

    await runBrowserFindInPage(null, "runtime-webview-find", {
      text: "cursor",
      forward: true,
      newSession: true,
    });
    await runBrowserFindInPage(null, "runtime-webview-find", {
      text: "cursor",
      forward: true,
      newSession: false,
    });
    await runBrowserFindInPage(null, "runtime-webview-find", {
      text: "cursor",
      forward: false,
      newSession: false,
    });

    expect(calls).toEqual([
      ["cursor", { forward: true, findNext: true }],
      ["cursor", { forward: true, findNext: false }],
      ["cursor", { forward: false, findNext: false }],
    ]);
  });
});
