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
  setForwardedShortcuts: recordCall("setForwardedShortcuts"), createTab: recordCall("createTab"),
  closeTab: recordCall("closeTab"), registerWebview: recordCall("registerWebview"),
  navigate: recordCall("navigate"), goBack: recordCall("goBack"), goForward: recordCall("goForward"),
  refresh: recordCall("refresh"), stopLoading: recordCall("stopLoading"),
  zoomIn: recordCall("zoomIn"), zoomOut: recordCall("zoomOut"), resetZoom: recordCall("resetZoom"),
  setZoomFactor: recordCall("setZoomFactor"), hardReload: recordCall("hardReload"),
  setAudioMuted: recordCall("setAudioMuted"), openDevTools: recordCall("openDevTools"),
  getPreviewConfig: async () => ({ partition: "persist:goat2-browser", webPreferences: "sandbox=yes" }),
  onStateChange: (listener: StateListener) => { stateListeners.add(listener); return () => { stateListeners.delete(listener); }; },
  onOpenLink: () => () => undefined,
  onAgentTab: (listener: (request: AgentTabRequest) => void) => { agentTabListeners.add(listener); return () => { agentTabListeners.delete(listener); }; },
  captureScreenshot: recordCall("captureScreenshot"), revealArtifact: recordCall("revealArtifact"),
  copyArtifactToClipboard: recordCall("copyArtifactToClipboard"),
  recording: {
    startScreencast: recordCall("startScreencast"), stopScreencast: recordCall("stopScreencast"),
    save: recordCall("save"), onInput: () => () => undefined, onPrivate: () => () => undefined,
  },
});

(window as unknown as { goat2Desktop: unknown }).goat2Desktop = Object.freeze({
  platform: "darwin",
  preview: fakePreview,
});

if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
}
if (typeof Element.prototype.getAnimations !== "function") { Element.prototype.getAnimations = () => []; }
if (typeof Element.prototype.scrollTo !== "function") {
  Element.prototype.scrollTo = function (this: Element, optionsOrX?: ScrollToOptions | number, y?: number) {
    if (typeof optionsOrX === "number") { this.scrollLeft = optionsOrX; this.scrollTop = y ?? 0; }
    else if (optionsOrX) {
      if (optionsOrX.left !== undefined) this.scrollLeft = optionsOrX.left;
      if (optionsOrX.top !== undefined) this.scrollTop = optionsOrX.top;
    }
  };
}
if (typeof globalThis.CSS === "undefined" || typeof globalThis.CSS.escape !== "function") {
  const escapeCss = (value: string) => value.replaceAll("\\", "\\\\").replaceAll('"', '\\"');
  (globalThis as unknown as { CSS: { escape: (value: string) => string } }).CSS = { escape: escapeCss };
}
if (typeof window.matchMedia !== "function") {
  window.matchMedia = () => ({ matches: false, media: "", onchange: null, addEventListener: () => undefined, removeEventListener: () => undefined, addListener: () => undefined, removeListener: () => undefined, dispatchEvent: () => false }) as MediaQueryList;
}

const {
  acquireBrowserSurface,
  acquireBrowserSurfaceActivity,
  useBrowserSurfaceStore,
} = await import("../../../browser/browserSurfaceStore");
const { dispatchPreviewAction } = await import("../../../components/preview/previewActionBus");
const { useRightPanelStore } = await import("../../../rightPanelStore");
const { V1Boundary } = await import("../../V1Boundary");
const {
  applyPreviewDesktopState,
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
const {
  restoreSuspendedWebviewTab,
  touchAndReconcileWebviewTab,
  useWebviewLruPoolStore,
} = await import("./webviewLruPool");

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

function mountTestRoot() {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return { container, root };
}

function makeDesktopOverlay(
  navStatus: Parameters<typeof applyPreviewDesktopState>[2] extends infer O
    ? NonNullable<O>["navStatus"]
    : never,
  patch: Partial<NonNullable<Parameters<typeof applyPreviewDesktopState>[2]>> = {},
): NonNullable<Parameters<typeof applyPreviewDesktopState>[2]> {
  return {
    hasWebContents: true,
    navStatus,
    canGoBack: false,
    canGoForward: false,
    loading: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller: "none",
    favicon: null,
    ...patch,
  };
}

function seedOpenTab(tabId: string, url: string): string {
  openGoat2BrowserTab(ref, tabId, url);
  useRightPanelStore.getState().openBrowser(ref, tabId);
  return goat2RuntimeTabId(ref, tabId);
}

async function submitAddressUrl(container: ParentNode, nextUrl: string): Promise<void> {
  const form = container.querySelector("form");
  const input = container.querySelector<HTMLInputElement>("[data-preview-url-input]");
  expect(form).not.toBeNull();
  expect(input).not.toBeNull();
  const nativeSetter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  await act(async () => {
    nativeSetter?.call(input, nextUrl);
    input?.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => {
    form?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    await Promise.resolve();
  });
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
    const { container, root } = mountTestRoot();

    await act(async () => {
      root.render(
        <V1Boundary>
          <Goat2BrowserHost />
        </V1Boundary>,
      );
    });
    await flushHost();

    let rt1 = "";
    let rt2 = "";
    let rt3 = "";
    let rt4 = "";
    let s1!: ReturnType<typeof showAndHideTab>;
    let s2!: ReturnType<typeof showAndHideTab>;
    let s3!: ReturnType<typeof showAndHideTab>;
    let s4!: ReturnType<typeof showAndHideTab>;
    await act(async () => {
      rt1 = seedOpenTab("tab-1", "https://one.example.test/");
      rt2 = seedOpenTab("tab-2", "https://two.example.test/");
      rt3 = seedOpenTab("tab-3", "https://three.example.test/");
      rt4 = seedOpenTab("tab-4", "https://four.example.test/");
      s1 = showAndHideTab(rt1);
      s2 = showAndHideTab(rt2);
      s3 = showAndHideTab(rt3);
      s4 = showAndHideTab(rt4);
    });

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
    const { container, root } = mountTestRoot();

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
    let rtCursor = "";
    let rtCapture = "";
    let rtIdle1 = "";
    let rtActive = "";
    let sCursor!: ReturnType<typeof showAndHideTab>;
    let sCapture!: ReturnType<typeof showAndHideTab>;
    let sIdle1!: ReturnType<typeof showAndHideTab>;
    let sActive!: ReturnType<typeof showAndHideTab>;
    await act(async () => {
      rtCursor = seedOpenTab("cursor-tab", "https://cursor.example.test/");
      rtCapture = seedOpenTab("capture-tab", "https://capture.example.test/");
      rtIdle1 = seedOpenTab("idle-1", "https://idle1.example.test/");
      rtActive = seedOpenTab("active-tab", "https://active.example.test/");
      sCursor = showAndHideTab(rtCursor);
      sCapture = showAndHideTab(rtCapture);
      sIdle1 = showAndHideTab(rtIdle1);
      sActive = showAndHideTab(rtActive);
    });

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

    // Transient controller === "human" input inside the agent-opened tab must NOT unpin or evict it.
    await act(async () => {
      emitDesktopState(rtAgent, "https://agent.example.test/", "Agent Tab", { controller: "human" });
    });
    await flushHost();
    expect(useWebviewLruPoolStore.getState().agentPinnedTabIds.has(rtAgent)).toBe(true);
    expect(mountedWebviewTabIds(container)).toContain(rtAgent);
    expect(bridgeCalls).not.toContainEqual(["closeTab", rtAgent]);

    // Explicit agent close releases the pin and unmounts the guest.
    await act(async () => {
      for (const listener of agentTabListeners) {
        listener({ action: "close", threadKey, tabId: "agent-tab" });
      }
    });
    await flushHost();
    expect(useWebviewLruPoolStore.getState().agentPinnedTabIds.has(rtAgent)).toBe(false);
    expect(mountedWebviewTabIds(container)).not.toContain(rtAgent);
  });

  it("restores a suspended tab on click or focus, remounts <webview> at its captured URL, and clears restoring state on attach", async () => {
    const rt1 = seedOpenTab("tab-1", "https://restore.example.test/initial");
    const rt2 = seedOpenTab("tab-2", "https://two.example.test/");
    const rt3 = seedOpenTab("tab-3", "https://three.example.test/");
    const rt4 = seedOpenTab("tab-4", "https://four.example.test/");
    setSpacePreviewThumbnail(ref.threadId, "tab-1", "data:image/jpeg;base64,RESTORETHUMB");

    const { container, root } = mountTestRoot();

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

    let s1!: ReturnType<typeof showAndHideTab>;
    let s2!: ReturnType<typeof showAndHideTab>;
    let s3!: ReturnType<typeof showAndHideTab>;
    let s4!: ReturnType<typeof showAndHideTab>;
    await act(async () => {
      s1 = showAndHideTab(rt1);
      s2 = showAndHideTab(rt2);
      s3 = showAndHideTab(rt3);
      s4 = showAndHideTab(rt4);
    });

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

  it("restores, refreshes, or navigates a suspended LoadFailed tab even when 3 protected agent tabs are live", async () => {
    const { container, root } = mountTestRoot();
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
                { id: "browser:agent-1", kind: "preview", resourceId: "agent-1" },
                { id: "browser:agent-2", kind: "preview", resourceId: "agent-2" },
                { id: "browser:agent-3", kind: "preview", resourceId: "agent-3" },
                { id: "browser:failed-restore", kind: "preview", resourceId: "failed-restore" },
                { id: "browser:failed-refresh", kind: "preview", resourceId: "failed-refresh" },
                { id: "browser:failed-nav", kind: "preview", resourceId: "failed-nav" },
              ]}
            />
          </V1Boundary>,
        );
      });
    };

    const rtAgent1 = goat2RuntimeTabId(ref, "agent-1");
    const rtAgent2 = goat2RuntimeTabId(ref, "agent-2");
    const rtAgent3 = goat2RuntimeTabId(ref, "agent-3");
    const rtFailedRestore = seedOpenTab("failed-restore", "https://down-restore.example.test/");
    const rtFailedRefresh = seedOpenTab("failed-refresh", "https://down-refresh.example.test/");
    const rtFailedNav = seedOpenTab("failed-nav", "https://down-nav.example.test/");

    const seedLoadFailed = (tabId: string, url: string) => {
      applyPreviewDesktopState(
        ref,
        tabId,
        makeDesktopOverlay(
          { _tag: "LoadFailed", url, title: "", code: -102, description: "ERR_CONNECTION_REFUSED" },
          { canGoBack: true, canGoForward: true },
        ),
      );
    };

    seedLoadFailed("failed-restore", "https://down-restore.example.test/");
    seedLoadFailed("failed-refresh", "https://down-refresh.example.test/");
    seedLoadFailed("failed-nav", "https://down-nav.example.test/");

    renderView("failed-restore");
    await flushHost();

    // Open 3 protected agent tabs and suspend all three LoadFailed tabs.
    await act(async () => {
      for (const listener of agentTabListeners) {
        listener({ action: "open", threadKey, tabId: "agent-1", url: "https://a1.example.test/" });
        listener({ action: "open", threadKey, tabId: "agent-2", url: "https://a2.example.test/" });
        listener({ action: "open", threadKey, tabId: "agent-3", url: "https://a3.example.test/" });
      }
      touchAndReconcileWebviewTab(rtFailedRestore);
      touchAndReconcileWebviewTab(rtFailedRefresh);
      touchAndReconcileWebviewTab(rtFailedNav);
    });
    await flushHost();

    expect(mountedWebviewTabIds(container)).toEqual([rtAgent1, rtAgent2, rtAgent3].sort());
    expect(useWebviewLruPoolStore.getState().suspendedByRuntimeTabId[rtFailedRestore]).toBeDefined();
    expect(useWebviewLruPoolStore.getState().suspendedByRuntimeTabId[rtFailedRefresh]).toBeDefined();
    expect(useWebviewLruPoolStore.getState().suspendedByRuntimeTabId[rtFailedNav]).toBeDefined();

    // Suspended tab resets canGoBack/canGoForward to false and disables navigation buttons.
    const backButton = container.querySelector<HTMLButtonElement>('button[aria-label="Back"]');
    const forwardButton = container.querySelector<HTMLButtonElement>('button[aria-label="Forward"]');
    expect(backButton?.disabled).toBe(true);
    expect(forwardButton?.disabled).toBe(true);

    // 1) PreviewUnreachable takes precedence over the suspended card so LoadFailed errors stay visible;
    // clicking Reload clears LoadFailed -> Loading and remounts the webview cleanly.
    expect(container.querySelector("[data-preview-unreachable]")).not.toBeNull();
    expect(
      container.querySelector(`[data-browser-tab-suspended="${CSS.escape(rtFailedRestore)}"]`),
    ).toBeNull();
    const reloadButton = Array.from(container.querySelectorAll<HTMLButtonElement>("button")).find(
      (button) => button.textContent?.trim() === "Reload",
    );
    expect(reloadButton).toBeDefined();
    await act(async () => {
      reloadButton?.click();
    });
    await flushHost();

    expect(readGoat2ThreadBrowser(ref).desktopByTabId["failed-restore"]?.navStatus).toEqual({
      _tag: "Loading",
      url: "https://down-restore.example.test/",
      title: "",
    });
    expect(container.querySelector("[data-preview-unreachable]")).toBeNull();
    expect(mountedWebviewTabIds(container)).toContain(rtFailedRestore);
    expect(container.querySelector(`[data-browser-surface-slot="${CSS.escape(rtFailedRestore)}"]`)).not.toBeNull();

    // If the restored tab fails again with a real sized slot flipping visible true -> false while 3 protected
    // agent tabs are live, PreviewUnreachable stays visible (never looping back to "Tab suspended to save memory").
    const failedLease = acquireBrowserSurface(rtFailedRestore);
    cleanups.push(() => failedLease.release());
    await act(async () => {
      failedLease.present({ x: 0, y: 0, width: 900, height: 600 }, true);
    });
    await flushHost();
    await act(async () => {
      seedLoadFailed("failed-restore", "https://down-restore.example.test/");
      failedLease.present({ x: 0, y: 0, width: 900, height: 600 }, false);
    });
    await flushHost();

    expect(useWebviewLruPoolStore.getState().restoringByRuntimeTabId[rtFailedRestore]).toBeUndefined();
    expect(container.querySelector("[data-preview-unreachable]")).not.toBeNull();
    expect(
      container.querySelector(`[data-browser-tab-suspended="${CSS.escape(rtFailedRestore)}"]`),
    ).toBeNull();

    // 2) Refresh on suspended LoadFailed tab clears LoadFailed -> Loading and mounts webview cleanly.
    renderView("failed-refresh");
    await flushHost();
    await act(async () => {
      dispatchPreviewAction("refresh");
    });
    await flushHost();

    expect(readGoat2ThreadBrowser(ref).desktopByTabId["failed-refresh"]?.navStatus).toEqual({
      _tag: "Loading",
      url: "https://down-refresh.example.test/",
      title: "",
    });
    expect(mountedWebviewTabIds(container)).toContain(rtFailedRefresh);

    // 3) Navigating suspended LoadFailed tab to a new URL clears LoadFailed and remounts webview at the new URL.
    renderView("failed-nav");
    await flushHost();
    bridgeCalls.length = 0;
    await submitAddressUrl(container, "https://healthy.example.test/home");
    await flushHost();

    expect(readGoat2ThreadBrowser(ref).desktopByTabId["failed-nav"]?.navStatus).toEqual({
      _tag: "Loading",
      url: "https://healthy.example.test/home",
      title: "",
    });
    const navWebview = container.querySelector<HTMLElement>(
      `webview[data-preview-tab="${CSS.escape(rtFailedNav)}"]`,
    );
    expect(navWebview).not.toBeNull();
    expect(navWebview?.getAttribute("src")).toBe("https://healthy.example.test/home");
    expect(bridgeCalls).not.toContainEqual(["navigate", rtFailedNav, "https://healthy.example.test/home"]);
  });

  it("handles same-tick evict->restore remount, LoadFailed while restoring, URL submit while restoring, and outer-only wrapper scroll restore", async () => {
    const rt1 = seedOpenTab("tab-1", "https://first.example.test/start");
    const rt2 = seedOpenTab("tab-2", "https://two.example.test/");
    const rt3 = seedOpenTab("tab-3", "https://three.example.test/");
    const rt4 = seedOpenTab("tab-4", "https://four.example.test/");

    const { container, root } = mountTestRoot();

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

    await act(async () => {
      touchAndReconcileWebviewTab(rt1);
      touchAndReconcileWebviewTab(rt2);
      touchAndReconcileWebviewTab(rt3);
      emitDesktopState(rt1, "https://first.example.test/start", "Start");
      useBrowserSurfaceStore.getState().presentContent(rt1, {
        x: 0,
        y: 0,
        width: 800,
        height: 600,
        scale: 1,
        scrollLeft: 24,
        scrollTop: 180,
      });
    });
    await flushHost();

    const originalWebview = container.querySelector<HTMLElement>(
      `webview[data-preview-tab="${CSS.escape(rt1)}"]`,
    );
    expect(originalWebview).not.toBeNull();

    // Same-tick evict -> restore must bump mountGeneration and mount a fresh <webview> DOM element.
    await act(async () => {
      touchAndReconcileWebviewTab(rt4);
      restoreSuspendedWebviewTab(rt1);
    });
    await flushHost();

    const remountedWebview = container.querySelector<HTMLElement>(
      `webview[data-preview-tab="${CSS.escape(rt1)}"]`,
    );
    expect(remountedWebview).not.toBeNull();
    expect(remountedWebview).not.toBe(originalWebview);
    expect(useWebviewLruPoolStore.getState().mountGenerationByTabId[rt1]).toBe(1);

    // URL submit while restoring (before hasWebContents === true) remounts at the new URL without previewBridge.navigate.
    bridgeCalls.length = 0;
    await submitAddressUrl(container, "https://first.example.test/override");
    await flushHost();

    const overriddenWebview = container.querySelector<HTMLElement>(
      `webview[data-preview-tab="${CSS.escape(rt1)}"]`,
    );
    expect(overriddenWebview).not.toBeNull();
    expect(overriddenWebview).not.toBe(remountedWebview);
    expect(overriddenWebview?.getAttribute("src")).toBe("https://first.example.test/override");
    expect(useWebviewLruPoolStore.getState().mountGenerationByTabId[rt1]).toBe(2);
    expect(bridgeCalls).not.toContainEqual(["navigate", rt1, "https://first.example.test/override"]);

    // LoadFailed while restoring (even with webContentsId: null) clears restoring state and renders PreviewUnreachable.
    await act(async () => {
      emitDesktopState(rt1, "https://first.example.test/override", "", {
        webContentsId: null,
        navStatus: {
          kind: "LoadFailed",
          url: "https://first.example.test/override",
          title: "",
          code: -105,
          description: "ERR_NAME_NOT_RESOLVED",
        },
      });
    });
    await flushHost();

    expect(useWebviewLruPoolStore.getState().restoringByRuntimeTabId[rt1]).toBeUndefined();
    expect(container.querySelector(`[data-browser-tab-restoring="${CSS.escape(rt1)}"]`)).toBeNull();
    expect(container.querySelector("[data-preview-unreachable]")).not.toBeNull();

    // Finding #7: Restoring a tab with saved wrapper scroll restores ONLY outer [data-preview-viewport] scrollTo
    // and NEVER calls inner webview.executeJavaScript("window.scrollTo(...)").
    await act(async () => {
      touchAndReconcileWebviewTab(rt2);
      touchAndReconcileWebviewTab(rt3);
      touchAndReconcileWebviewTab(rt4);
      useWebviewLruPoolStore.setState((state) => ({
        suspendedByRuntimeTabId: {
          ...state.suspendedByRuntimeTabId,
          [rt1]: {
            runtimeTabId: rt1,
            tabId: "tab-1",
            threadId: ref.threadId,
            url: "https://first.example.test/scrolled",
            title: "Scrolled",
            favicon: null,
            thumbnailDataUrl: null,
            isPrivate: false,
            scrollLeft: 32,
            scrollTop: 240,
            suspendedAt: 1,
          },
        },
      }));
      restoreSuspendedWebviewTab(rt1);
    });
    await flushHost();

    const wrapper = container.querySelector<HTMLElement>(
      `[data-preview-viewport="${CSS.escape(rt1)}"]`,
    );
    const guestWebview = container.querySelector<
      HTMLElement & { executeJavaScript?: (code: string, userGesture?: boolean) => Promise<unknown> }
    >(`webview[data-preview-tab="${CSS.escape(rt1)}"]`);
    expect(wrapper).not.toBeNull();
    expect(guestWebview).not.toBeNull();
    const wrapperScrollSpy = vi.spyOn(wrapper!, "scrollTo");
    const executeJsSpy = vi.fn(async () => undefined);
    guestWebview!.executeJavaScript = executeJsSpy;

    await act(async () => {
      emitDesktopState(rt1, "https://first.example.test/scrolled", "Scrolled", {
        webContentsId: 101,
      });
    });
    await flushHost();

    expect(wrapperScrollSpy).toHaveBeenCalledWith({ left: 32, top: 240 });
    expect(executeJsSpy).not.toHaveBeenCalled();
  });

  it("renders BrowserTabSuspendedSurface inside BrowserSurfaceSlot children with pointer-events-auto for sheet-mode portaling, and falls back only when surface slot is not visible", async () => {
    const rt1 = seedOpenTab("slot-tab", "https://slot.example.test/");
    applyPreviewDesktopState(
      ref,
      "slot-tab",
      makeDesktopOverlay(
        { _tag: "Success", url: "https://slot.example.test/", title: "Slot Tab" },
        { hasWebContents: false, zoomFactor: 1.25 },
      ),
    );
    const { container, root } = mountTestRoot();

    await act(async () => {
      useWebviewLruPoolStore.setState((state) => ({
        restoringByRuntimeTabId: {
          ...state.restoringByRuntimeTabId,
          [rt1]: {
            runtimeTabId: rt1,
            tabId: "slot-tab",
            threadId: ref.threadId,
            url: "https://slot.example.test/",
            title: "Slot Tab",
            favicon: null,
            thumbnailDataUrl: null,
            isPrivate: false,
            scrollLeft: 0,
            scrollTop: 0,
            suspendedAt: 1,
          },
        },
      }));
      root.render(
        <V1Boundary>
          <V1BrowserTab
            threadRef={ref}
            tabId="slot-tab"
            visible
            surfaces={[{ id: "browser:slot-tab", kind: "preview", resourceId: "slot-tab" }]}
          />
        </V1Boundary>,
      );
    });
    await flushHost();

    // Rendered exactly once inside BrowserSurfaceSlot children (before ZoomIndicator), with pointer-events-auto
    // so BrowserSurfaceSlot's pointer-events-none sheet portal still allows clicking Restore/Retry.
    const restoringNodes = container.querySelectorAll<HTMLElement>(
      `[data-browser-tab-restoring="${CSS.escape(rt1)}"]`,
    );
    expect(restoringNodes).toHaveLength(1);
    const restoringCard = restoringNodes[0];
    expect(restoringCard?.className).toContain("pointer-events-auto");
    const slotNode = container.querySelector<HTMLElement>(
      `[data-browser-surface-slot="${CSS.escape(rt1)}"]`,
    );
    const zoomNode = container.querySelector<HTMLElement>("[data-zoom-indicator]");
    expect(slotNode).not.toBeNull();
    if (zoomNode && restoringCard) {
      expect(
        Boolean(restoringCard.compareDocumentPosition(zoomNode) & Node.DOCUMENT_POSITION_FOLLOWING),
      ).toBe(true);
    }

    // Retry button on restoring overlay bumps mountGeneration cleanly.
    const retryButton = container.querySelector<HTMLButtonElement>(
      `[data-browser-retry-restore="${CSS.escape(rt1)}"]`,
    );
    expect(retryButton).not.toBeNull();
    await act(async () => {
      retryButton?.click();
    });
    await flushHost();
    expect(useWebviewLruPoolStore.getState().mountGenerationByTabId[rt1]).toBe(1);
  });

  it("reconciles hidden restored tabs back within MAX_LIVE_WEBVIEWS once hasWebContents settles", async () => {
    const { root } = mountTestRoot();
    const rtUser = seedOpenTab("hidden-user", "https://hidden-user.example.test/");
    act(() => {
      root.render(
        <V1Boundary>
          <Goat2BrowserHost />
        </V1Boundary>,
      );
    });
    await flushHost();

    // Pin 3 agent tabs so idle budget is 0, suspend rtUser, then start restoring rtUser while hidden.
    await act(async () => {
      for (const listener of agentTabListeners) {
        listener({ action: "open", threadKey, tabId: "agent-a", url: "https://a.example.test/" });
        listener({ action: "open", threadKey, tabId: "agent-b", url: "https://b.example.test/" });
        listener({ action: "open", threadKey, tabId: "agent-c", url: "https://c.example.test/" });
      }
      touchAndReconcileWebviewTab(rtUser);
    });
    await flushHost();
    expect(useWebviewLruPoolStore.getState().suspendedByRuntimeTabId[rtUser]).toBeDefined();

    await act(async () => {
      useWebviewLruPoolStore.getState().restoreSuspendedTab(rtUser);
    });
    await flushHost();
    expect(useWebviewLruPoolStore.getState().liveTabIds.has(rtUser)).toBe(true);

    // Once hasWebContents settles while rtUser is still hidden (not visible), pool reconciles immediately.
    await act(async () => {
      applyPreviewDesktopState(
        ref,
        "hidden-user",
        makeDesktopOverlay({ _tag: "Success", url: "https://hidden-user.example.test/", title: "Hidden User" }),
      );
    });
    await flushHost();

    expect(useWebviewLruPoolStore.getState().restoringByRuntimeTabId[rtUser]).toBeUndefined();
    expect(useWebviewLruPoolStore.getState().liveTabIds.has(rtUser)).toBe(false);
    expect(useWebviewLruPoolStore.getState().suspendedByRuntimeTabId[rtUser]).toBeDefined();
  });
});
