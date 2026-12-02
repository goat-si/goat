// @vitest-environment jsdom
import type { DesktopPreviewTabState } from "@goat/contracts";
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

type StateListener = (tabId: string, state: DesktopPreviewTabState) => void;
type AgentTabRequest =
  | { readonly action: "open"; readonly threadKey: string; readonly tabId: string; readonly url: string }
  | { readonly action: "close"; readonly threadKey: string; readonly tabId: string };

const stateListeners = new Set<StateListener>();
const agentTabListeners = new Set<(request: AgentTabRequest) => void>();
const bridgeCalls: Array<[string, ...unknown[]]> = [];

const recordCall =
  (name: string) =>
  async (...args: unknown[]) => {
    bridgeCalls.push([name, ...args]);
  };

const fakePreview = Object.freeze({
  setForwardedShortcuts: recordCall("setForwardedShortcuts"),
  createTab: recordCall("createTab"),
  closeTab: recordCall("closeTab"),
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
  getPreviewConfig: async () => ({
    partition: "persist:goat2-browser",
    webPreferences: "sandbox=yes",
  }),
  onStateChange: (listener: StateListener) => {
    stateListeners.add(listener);
    return () => {
      stateListeners.delete(listener);
    };
  },
  onOpenLink: () => () => undefined,
  onAgentTab: (listener: (request: AgentTabRequest) => void) => {
    agentTabListeners.add(listener);
    return () => {
      agentTabListeners.delete(listener);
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
if (typeof Element.prototype.scrollTo !== "function") {
  Element.prototype.scrollTo = function (
    this: Element,
    optionsOrX?: ScrollToOptions | number,
    y?: number,
  ) {
    if (typeof optionsOrX === "number") {
      this.scrollLeft = optionsOrX;
      this.scrollTop = y ?? 0;
    } else if (optionsOrX) {
      if (optionsOrX.left !== undefined) this.scrollLeft = optionsOrX.left;
      if (optionsOrX.top !== undefined) this.scrollTop = optionsOrX.top;
    }
  };
}
if (typeof globalThis.CSS === "undefined" || typeof globalThis.CSS.escape !== "function") {
  const escapeCss = (value: string) => value.replaceAll("\\", "\\\\").replaceAll('"', '\\"');
  (globalThis as unknown as { CSS: { escape: (value: string) => string } }).CSS = {
    escape: escapeCss,
  };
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

const {
  acquireBrowserSurface,
  acquireBrowserSurfaceActivity,
  useBrowserSurfaceStore,
} = await import("../../../browser/browserSurfaceStore");
const { useRightPanelStore } = await import("../../../rightPanelStore");
const { V1Boundary } = await import("../../V1Boundary");
const {
  openGoat2BrowserTab,
  readGoat2ThreadBrowser,
  removeGoat2BrowserTabs,
} = await import("../../previewStateStore");
const { resetSpaceThumbnailsForTests, setSpacePreviewThumbnail } = await import(
  "../preview/spacePreviewModel"
);
const { rightPanelThreadRef } = await import("../rightPanel/V1ThreadRightPanel");
const { applyAgentCursorFrame, resetAgentCursorStoreForTests } = await import("./agentCursorStore");
const {
  Goat2BrowserHost,
  goat2RuntimeTabId,
  resetAgentOpenedThreadsForTests,
} = await import("./Goat2BrowserHost");
const { V1BrowserTab } = await import("./V1BrowserTab");
const { useWebviewLruPoolStore } = await import("./webviewLruPool");

const THREAD = "host-lru-component";
const ref = rightPanelThreadRef(THREAD);
const threadKey = `${ref.environmentId}:${ref.threadId}`;
const cleanups: Array<() => void> = [];

async function flushHost(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
    await new Promise((resolve) => setTimeout(resolve, 15));
  });
}

function emitDesktopState(
  runtimeTabId: string,
  url: string,
  title: string,
  patch: Partial<DesktopPreviewTabState> = {},
): void {
  const state: DesktopPreviewTabState = {
    tabId: runtimeTabId,
    webContentsId: 42,
    navStatus: { kind: "Success", url, title },
    canGoBack: false,
    canGoForward: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller: "none",
    capturing: false,
    updatedAt: "now",
    ...patch,
  };
  for (const listener of [...stateListeners]) listener(runtimeTabId, state);
}

function makeCursorSnapshot(
  targetId: string,
  phase: AgentCursorSnapshot["phase"],
  sequence: number,
): AgentCursorSnapshot {
  return {
    identity: {
      environmentId: ref.environmentId,
      runId: "run-lru",
      turnId: "turn-lru",
      targetId,
      generation: 1,
      sequence,
    },
    phase,
    point: { x: 0.4, y: 0.6 },
    label: "Agent",
  };
}

function seedOpenTab(tabId: string, url: string): string {
  openGoat2BrowserTab(ref, tabId, url);
  useRightPanelStore.getState().openBrowser(ref, tabId);
  return goat2RuntimeTabId(ref, tabId);
}

function showAndHideTab(runtimeTabId: string): { show: () => void; hide: () => void } {
  const lease = acquireBrowserSurface(runtimeTabId);
  cleanups.push(() => lease.release());
  return {
    show: () => lease.present({ x: 0, y: 0, width: 800, height: 600 }, true, 0, 30),
    hide: () => lease.present({ x: 0, y: 0, width: 800, height: 600 }, false, 0, 30),
  };
}

function mountedWebviewTabIds(root: ParentNode): string[] {
  return [...root.querySelectorAll<HTMLElement>("webview")].map(
    (node) => node.getAttribute("data-preview-tab") ?? "",
  );
}

afterEach(async () => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  await flushHost();
  const tabIds = Object.keys(readGoat2ThreadBrowser(ref).tabs);
  removeGoat2BrowserTabs(threadKey, tabIds);
  useRightPanelStore.getState().removeThread(ref);
  useBrowserSurfaceStore.setState({ byTabId: {}, activityByTabId: {} });
  resetAgentCursorStoreForTests();
  resetSpaceThumbnailsForTests();
  resetAgentOpenedThreadsForTests();
  bridgeCalls.length = 0;
  stateListeners.clear();
  agentTabListeners.clear();
  vi.restoreAllMocks();
});

describe("Goat2BrowserHost + V1BrowserTab LRU webview suspension and reclamation", () => {
  it("evicts the LRU idle <webview> beyond 3 tabs, unmounts it from the DOM, and calls previewBridge.closeTab", async () => {
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    await act(async () => {
      root.render(
        <V1Boundary>
          <Goat2BrowserHost />
        </V1Boundary>,
      );
    });
    await flushHost();

    const rt1 = seedOpenTab("tab-1", "https://one.example.test/");
    const rt2 = seedOpenTab("tab-2", "https://two.example.test/");
    const rt3 = seedOpenTab("tab-3", "https://three.example.test/");
    const rt4 = seedOpenTab("tab-4", "https://four.example.test/");

    const s1 = showAndHideTab(rt1);
    const s2 = showAndHideTab(rt2);
    const s3 = showAndHideTab(rt3);
    const s4 = showAndHideTab(rt4);

    // Visit tabs 1 -> 2 -> 3 sequentially so 3 live webviews are mounted.
    await act(async () => {
      s1.show();
    });
    await flushHost();
    await act(async () => {
      emitDesktopState(rt1, "https://one.example.test/deep-link", "Page One");
      s1.hide();
      s2.show();
    });
    await flushHost();
    await act(async () => {
      emitDesktopState(rt2, "https://two.example.test/", "Page Two");
      s2.hide();
      s3.show();
    });
    await flushHost();
    await act(async () => {
      emitDesktopState(rt3, "https://three.example.test/", "Page Three");
    });
    await flushHost();

    expect(mountedWebviewTabIds(container)).toHaveLength(3);
    expect(mountedWebviewTabIds(container)).toContain(rt1);
    expect(mountedWebviewTabIds(container)).toContain(rt2);
    expect(mountedWebviewTabIds(container)).toContain(rt3);

    // Switching to tab 4 exceeds MAX_LIVE_WEBVIEWS = 3 -> tab 1 (LRU idle) is evicted, unmounted, and closed via previewBridge.
    bridgeCalls.length = 0;
    await act(async () => {
      s3.hide();
      s4.show();
    });
    await flushHost();

    const liveAfterEviction = mountedWebviewTabIds(container);
    expect(liveAfterEviction).toHaveLength(3);
    expect(liveAfterEviction).not.toContain(rt1);
    expect(liveAfterEviction).toContain(rt2);
    expect(liveAfterEviction).toContain(rt3);
    expect(liveAfterEviction).toContain(rt4);
    expect(bridgeCalls).toContainEqual(["closeTab", rt1]);

    // Suspended snapshot preserves latest navigated URL and title.
    const suspended = useWebviewLruPoolStore.getState().suspendedByRuntimeTabId[rt1];
    expect(suspended).toMatchObject({
      runtimeTabId: rt1,
      url: "https://one.example.test/deep-link",
      title: "Page One",
    });
  });

  it("never evicts an active visible tab or agent-attached <webview> even when 4+ tabs are opened", async () => {
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    await act(async () => {
      root.render(
        <V1Boundary>
          <Goat2BrowserHost />
        </V1Boundary>,
      );
    });
    await flushHost();

    // Open an agent tab via bridge.onAgentTab (oldest tab, pinned by agent).
    const rtAgent = goat2RuntimeTabId(ref, "agent-tab");
    await act(async () => {
      for (const listener of agentTabListeners) {
        listener({ action: "open", threadKey, tabId: "agent-tab", url: "https://agent.example.test/" });
      }
    });
    await flushHost();

    // Open a tab controlled by agent cursor and another with active capture activity.
    const rtCursor = seedOpenTab("cursor-tab", "https://cursor.example.test/");
    const rtCapture = seedOpenTab("capture-tab", "https://capture.example.test/");
    const rtIdle1 = seedOpenTab("idle-1", "https://idle1.example.test/");
    const rtActive = seedOpenTab("active-tab", "https://active.example.test/");

    const sCursor = showAndHideTab(rtCursor);
    const sCapture = showAndHideTab(rtCapture);
    const sIdle1 = showAndHideTab(rtIdle1);
    const sActive = showAndHideTab(rtActive);

    await act(async () => {
      sCursor.show();
      applyAgentCursorFrame(ref.threadId, makeCursorSnapshot(rtCursor, "acting", 1));
    });
    await flushHost();
    await act(async () => {
      sCursor.hide();
      sCapture.show();
      const releaseCapture = acquireBrowserSurfaceActivity(rtCapture);
      cleanups.push(releaseCapture);
    });
    await flushHost();
    await act(async () => {
      sCapture.hide();
      sIdle1.show();
    });
    await flushHost();
    await act(async () => {
      sIdle1.hide();
      sActive.show();
    });
    await flushHost();

    // All 4 protected tabs (agent-pinned, cursor-active, capture-active, active-visible) stay mounted;
    // only the idle tab is evicted!
    const liveIds = mountedWebviewTabIds(container);
    expect(liveIds).toContain(rtAgent);
    expect(liveIds).toContain(rtCursor);
    expect(liveIds).toContain(rtCapture);
    expect(liveIds).toContain(rtActive);
    expect(liveIds).not.toContain(rtIdle1);
    expect(bridgeCalls).toContainEqual(["closeTab", rtIdle1]);
    expect(bridgeCalls).not.toContainEqual(["closeTab", rtAgent]);
    expect(bridgeCalls).not.toContainEqual(["closeTab", rtCursor]);
    expect(bridgeCalls).not.toContainEqual(["closeTab", rtCapture]);
    expect(bridgeCalls).not.toContainEqual(["closeTab", rtActive]);
  });

  it("restores a suspended tab on click or focus, remounts <webview> at its captured URL, and clears restoring state on attach", async () => {
    const rt1 = seedOpenTab("tab-1", "https://restore.example.test/initial");
    const rt2 = seedOpenTab("tab-2", "https://two.example.test/");
    const rt3 = seedOpenTab("tab-3", "https://three.example.test/");
    const rt4 = seedOpenTab("tab-4", "https://four.example.test/");
    setSpacePreviewThumbnail(ref.threadId, "tab-1", "data:image/jpeg;base64,RESTORETHUMB");

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    const renderView = (activeTabId: string) => {
      act(() => {
        root.render(
          <V1Boundary>
            <Goat2BrowserHost />
            <V1BrowserTab
              threadRef={ref}
              tabId={activeTabId}
              visible
              surfaces={[
                { id: "browser:tab-1", kind: "preview", resourceId: "tab-1" },
                { id: "browser:tab-2", kind: "preview", resourceId: "tab-2" },
                { id: "browser:tab-3", kind: "preview", resourceId: "tab-3" },
                { id: "browser:tab-4", kind: "preview", resourceId: "tab-4" },
              ]}
            />
          </V1Boundary>,
        );
      });
    };

    renderView("tab-1");
    await flushHost();

    const s1 = showAndHideTab(rt1);
    const s2 = showAndHideTab(rt2);
    const s3 = showAndHideTab(rt3);
    const s4 = showAndHideTab(rt4);

    // Load tab-1 and navigate to a deeper URL, then move through tabs 2, 3, 4 so tab-1 is suspended.
    await act(async () => {
      s1.show();
    });
    await flushHost();
    await act(async () => {
      emitDesktopState(rt1, "https://restore.example.test/article/42", "Article 42");
      s1.hide();
      s2.show();
    });
    await flushHost();
    await act(async () => {
      s2.hide();
      s3.show();
    });
    await flushHost();
    await act(async () => {
      s3.hide();
      s4.show();
    });
    await flushHost();

    expect(mountedWebviewTabIds(container)).not.toContain(rt1);
    expect(useWebviewLruPoolStore.getState().suspendedByRuntimeTabId[rt1]?.url).toBe(
      "https://restore.example.test/article/42",
    );

    // Render V1BrowserTab for the suspended tab (before surface slot auto-presents in jsdom 0x0 layout).
    renderView("tab-1");
    await flushHost();

    const suspendedSurface = container.querySelector<HTMLElement>(
      `[data-browser-tab-suspended="${CSS.escape(rt1)}"]`,
    );
    expect(suspendedSurface).not.toBeNull();
    expect(suspendedSurface?.textContent).toContain("Article 42");
    expect(suspendedSurface?.textContent).toContain("https://restore.example.test/article/42");
    expect(suspendedSurface?.textContent).toContain("Tab suspended to save memory");

    // Click "Restore tab" -> immediately remounts <webview> with captured URL and shows restoring state.
    const restoreButton = container.querySelector<HTMLButtonElement>(
      `[data-browser-restore-tab="${CSS.escape(rt1)}"]`,
    );
    expect(restoreButton).not.toBeNull();
    await act(async () => {
      restoreButton?.click();
    });
    await flushHost();

    const remountedWebview = container.querySelector<HTMLElement>(
      `webview[data-preview-tab="${CSS.escape(rt1)}"]`,
    );
    expect(remountedWebview).not.toBeNull();
    expect(remountedWebview?.getAttribute("src")).toBe("https://restore.example.test/article/42");
    expect(
      container.querySelector(`[data-browser-tab-restoring="${CSS.escape(rt1)}"]`),
    ).not.toBeNull();
    expect(
      container.querySelector(`[data-browser-tab-suspended="${CSS.escape(rt1)}"]`),
    ).toBeNull();

    // Once the remounted guest attaches (hasWebContents === true), restoring overlay clears cleanly.
    await act(async () => {
      emitDesktopState(rt1, "https://restore.example.test/article/42", "Article 42", {
        webContentsId: 99,
      });
    });
    await flushHost();

    expect(
      container.querySelector(`[data-browser-tab-restoring="${CSS.escape(rt1)}"]`),
    ).toBeNull();
    expect(useWebviewLruPoolStore.getState().restoringByRuntimeTabId[rt1]).toBeUndefined();

    // Also verify auto-restore on focus: suspend tab-2 (evicted when tab-1 restored), then make tab-2 visible -> auto-restores!
    expect(useWebviewLruPoolStore.getState().suspendedByRuntimeTabId[rt2]).toBeDefined();
    expect(mountedWebviewTabIds(container)).not.toContain(rt2);
    await act(async () => {
      s4.hide();
      s2.show();
    });
    await flushHost();

    const autoRestored = container.querySelector<HTMLElement>(
      `webview[data-preview-tab="${CSS.escape(rt2)}"]`,
    );
    expect(autoRestored).not.toBeNull();
    expect(autoRestored?.getAttribute("src")).toBe("https://two.example.test/");
  });
});
