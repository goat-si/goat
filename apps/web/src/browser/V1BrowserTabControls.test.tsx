// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat2/client/runtime/shared/keybindings";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// Provide a fake window.goat2Desktop BEFORE importing previewBridge / V1BrowserTab.
const menuActionListeners = new Set<(action: string) => void>();
const bridgeCalls: Array<[string, ...unknown[]]> = [];
let windowZoomFactor = 1;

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
  getPreviewConfig: async () => ({ partition: "persist:goat2-browser", webPreferences: "sandbox=yes" }),
  onStateChange: () => () => undefined,
  onOpenLink: () => () => undefined,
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
  onMenuAction: (listener: (action: string) => void) => {
    menuActionListeners.add(listener);
    return () => {
      menuActionListeners.delete(listener);
    };
  },
  getWindowZoomFactor: () => windowZoomFactor,
});

// jsdom lacks ResizeObserver and getAnimations by default; BrowserSurfaceSlot / Base UI use them.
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

const { dispatchPreviewAction } = await import("../components/preview/previewActionBus");
const { useBrowserSurfaceStore } = await import("./browserSurfaceStore");
const { useBrowserLayoutZoomFactor } = await import("./useBrowserLayoutZoomFactor");
const { useRightPanelNewShortcut } = await import("../components/useRightPanelNewShortcut");
const { useRightPanelStore } = await import("../rightPanelStore");
const { V1Boundary } = await import("../V1Boundary");
const { scopedThreadKey } = await import("@goat2/client/scoped-refs");
const {
  resetBrowserHistoryForTests,
  useBrowserHistoryStore,
} = await import("../browserHistoryStore");
const {
  applyPreviewDesktopState,
  openGoat2BrowserTab,
  readGoat2ThreadBrowser,
  removeGoat2BrowserTabs,
} = await import("../previewStateStore");
const { rightPanelThreadRef } = await import("../rightPanel/V1ThreadRightPanel");
const { goat2RuntimeTabId } = await import("./Goat2BrowserHost");
const { useAgentBrowserSessions } = await import("../preview-sessions/agentBrowserSessions");
const { V1BrowserTab } = await import("./V1BrowserTab");
const { SANDBOX_OFF_ERROR } = await import("./PreviewUnreachable");

const THREAD = "stream4-browser-controls";
const ref = rightPanelThreadRef(THREAD);
const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  useRightPanelStore.getState().removeThread(ref);
  removeGoat2BrowserTabs(`${ref.environmentId}:${ref.threadId}`, ["tab-1"]);
  resetBrowserHistoryForTests();
  bridgeCalls.length = 0;
  menuActionListeners.clear();
  windowZoomFactor = 1;
  vi.restoreAllMocks();
});

function emitMenuAction(action: string) {
  for (const listener of [...menuActionListeners]) listener(action);
}

function mountBrowserTab(options: { readonly tabId: string | null; readonly visible?: boolean }) {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  const render = (visible = options.visible ?? true) => {
    act(() => {
      root.render(
        <V1Boundary>
          <V1BrowserTab
            threadRef={ref}
            tabId={options.tabId}
            visible={visible}
            surfaces={
              options.tabId
                ? [{ id: `browser:${options.tabId}`, kind: "preview", resourceId: options.tabId }]
                : []
            }
          />
        </V1Boundary>,
      );
    });
  };
  render(options.visible ?? true);
  return { container, render };
}

function seedLoadedTab(tabId: string, patch: Partial<Parameters<typeof applyPreviewDesktopState>[2]> = {}) {
  openGoat2BrowserTab(ref, tabId, "https://example.com/");
  applyPreviewDesktopState(ref, tabId, {
    hasWebContents: true,
    navStatus: { _tag: "Success", url: "https://example.com/", title: "Example" },
    canGoBack: true,
    canGoForward: true,
    loading: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller: "none",
    favicon: null,
    ...patch,
  } as unknown as Parameters<typeof applyPreviewDesktopState>[2]);
}

describe("V1BrowserTab controls, actions, recovery, and history", () => {
  it("handles previewActionBus and goat2Desktop.onMenuAction only while visible", () => {
    seedLoadedTab("tab-1");
    const runtimeTabId = goat2RuntimeTabId(ref, "tab-1");
    const { container, render } = mountBrowserTab({ tabId: "tab-1", visible: true });

    act(() => {
      dispatchPreviewAction("refresh");
      dispatchPreviewAction("back");
      dispatchPreviewAction("forward");
      dispatchPreviewAction("zoom-in");
      dispatchPreviewAction("zoom-out");
      dispatchPreviewAction("reset-zoom");
    });

    expect(bridgeCalls).toEqual([
      ["refresh", runtimeTabId],
      ["goBack", runtimeTabId],
      ["goForward", runtimeTabId],
      ["zoomIn", runtimeTabId],
      ["zoomOut", runtimeTabId],
      ["resetZoom", runtimeTabId],
    ]);

    bridgeCalls.length = 0;
    const urlInput = container.querySelector<HTMLInputElement>("[data-preview-url-input]")!;
    expect(document.activeElement).not.toBe(urlInput);

    act(() => {
      emitMenuAction("preview.focusUrl");
      emitMenuAction("preview.zoomIn");
      emitMenuAction("preview.zoomOut");
      emitMenuAction("preview.resetZoom");
    });

    expect(document.activeElement).toBe(urlInput);
    expect(bridgeCalls).toEqual([
      ["zoomIn", runtimeTabId],
      ["zoomOut", runtimeTabId],
      ["resetZoom", runtimeTabId],
    ]);

    // Hidden tabs ignore bus and menu actions.
    bridgeCalls.length = 0;
    render(false);
    act(() => {
      dispatchPreviewAction("refresh");
      emitMenuAction("preview.zoomIn");
    });
    expect(bridgeCalls).toEqual([]);
  });

  it("hard-reloads on the hard-reload bus action and on Shift+Click of Refresh, and a plain click still refreshes", () => {
    seedLoadedTab("tab-1");
    const runtimeTabId = goat2RuntimeTabId(ref, "tab-1");
    const { container, render } = mountBrowserTab({ tabId: "tab-1", visible: true });

    act(() => {
      dispatchPreviewAction("hard-reload");
    });
    expect(bridgeCalls).toEqual([["hardReload", runtimeTabId]]);

    const refresh = container.querySelector<HTMLButtonElement>('[aria-label="Refresh"]');
    expect(refresh).not.toBeNull();
    act(() => {
      refresh!.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, shiftKey: true }));
    });
    act(() => {
      refresh!.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    });
    expect(bridgeCalls).toEqual([
      ["hardReload", runtimeTabId],
      ["hardReload", runtimeTabId],
      ["refresh", runtimeTabId],
    ]);

    // A hidden tab ignores the bus action.
    bridgeCalls.length = 0;
    render(false);
    act(() => {
      dispatchPreviewAction("hard-reload");
    });
    expect(bridgeCalls).toEqual([]);
  });

  it("shows the hard reload chord beside Hard reload in the More menu", () => {
    seedLoadedTab("tab-1");
    vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
    const { container } = mountBrowserTab({ tabId: "tab-1", visible: true });
    const trigger = container.querySelector<HTMLButtonElement>('[aria-label="Preview menu"]');
    act(() => {
      trigger!.click();
    });
    const item = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) =>
      el.textContent?.includes("Hard reload"),
    );
    expect(item?.querySelector('[data-slot="menu-shortcut"]')?.textContent).toBe("\u21e7\u2318R");
  });

  it("opens the current URL externally via Open in system browser", () => {
    seedLoadedTab("tab-1");
    const openSpy = vi.spyOn(window, "open").mockReturnValue(null);
    const { container } = mountBrowserTab({ tabId: "tab-1", visible: true });

    const button = container.querySelector<HTMLButtonElement>('[aria-label="Open in system browser"]');
    expect(button).not.toBeNull();
    act(() => {
      button!.click();
    });
    expect(openSpy).toHaveBeenCalledWith("https://example.com/", "_blank", "noopener,noreferrer");
  });

  it("wires PreviewMoreMenu controls (DevTools, Hard Reload, Zoom, Mute, Device Toolbar)", async () => {
    seedLoadedTab("tab-1");
    const runtimeTabId = goat2RuntimeTabId(ref, "tab-1");
    const { container } = mountBrowserTab({ tabId: "tab-1", visible: true });

    const trigger = container.querySelector<HTMLButtonElement>('[aria-label="Preview menu"]');
    expect(trigger).not.toBeNull();
    act(() => {
      trigger!.click();
    });

    const clickMenuText = (label: string) => {
      const item = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) =>
        el.textContent?.includes(label),
      );
      expect(item, `expected menu item ${label}`).toBeTruthy();
      act(() => {
        item!.click();
      });
    };

    clickMenuText("Hard reload");
    expect(bridgeCalls).toContainEqual(["hardReload", runtimeTabId]);

    act(() => trigger!.click());
    clickMenuText("Open DevTools");
    expect(bridgeCalls).toContainEqual(["openDevTools", runtimeTabId]);

    act(() => trigger!.click());
    clickMenuText("Mute tab");
    expect(bridgeCalls).toContainEqual(["setAudioMuted", runtimeTabId, true]);

    act(() => trigger!.click());
    const zoomInBtn = document.querySelector<HTMLButtonElement>('[aria-label="Zoom in"]');
    const zoomOutBtn = document.querySelector<HTMLButtonElement>('[aria-label="Zoom out"]');
    const resetZoomBtn = document.querySelector<HTMLButtonElement>('[aria-label="Reset zoom"]');
    expect(zoomInBtn).not.toBeNull();
    expect(zoomOutBtn).not.toBeNull();
    expect(resetZoomBtn).not.toBeNull();
    act(() => {
      zoomInBtn!.click();
      zoomOutBtn!.click();
      resetZoomBtn!.click();
    });
    expect(bridgeCalls).toContainEqual(["zoomIn", runtimeTabId]);
    expect(bridgeCalls).toContainEqual(["zoomOut", runtimeTabId]);
    expect(bridgeCalls).toContainEqual(["resetZoom", runtimeTabId]);

    // Toggle device toolbar on -> sets non-fill viewport in previewStateStore (queued async).
    clickMenuText("Show device toolbar");
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(readGoat2ThreadBrowser(ref).viewportByTabId["tab-1"]?._tag).toBe("freeform");

    // Toggle device toolbar off -> returns to fill viewport.
    act(() => trigger!.click());
    clickMenuText("Hide device toolbar");
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(readGoat2ThreadBrowser(ref).viewportByTabId["tab-1"]?._tag).toBe("fill");
  });

  it("hides the device toolbar toggle in PreviewMoreMenu for agent-opened tabs", () => {
    seedLoadedTab("tab-1");
    const runtimeTabId = goat2RuntimeTabId(ref, "tab-1");
    act(() => {
      useAgentBrowserSessions.getState().open({
        environmentId: ref.environmentId,
        threadId: THREAD,
        tabId: "tab-1",
        runtimeTabId,
        url: "https://example.com/",
      });
    });
    try {
      const { container } = mountBrowserTab({ tabId: "tab-1", visible: true });
      const trigger = container.querySelector<HTMLButtonElement>('[aria-label="Preview menu"]');
      expect(trigger).not.toBeNull();
      act(() => {
        trigger!.click();
      });
      const labels = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].map((el) => el.textContent?.trim());
      // The Hard reload item also shows its chord (Cmd+Shift+R / Ctrl+Shift+R).
      expect(labels.some((label) => label?.startsWith("Hard reload"))).toBe(true);
      expect(labels).toContain("Open DevTools");
      expect(labels.some((label) => label?.includes("device toolbar"))).toBe(false);
    } finally {
      act(() => {
        useAgentBrowserSessions.getState().close(runtimeTabId);
      });
    }
  });

  it("hides the webview surface and renders PreviewUnreachable recovery on LoadFailed", () => {
    seedLoadedTab("tab-1", {
      navStatus: {
        _tag: "LoadFailed",
        url: "http://localhost:4173/",
        title: "",
        code: -102,
        description: "ERR_CONNECTION_REFUSED",
      },
    });
    const runtimeTabId = goat2RuntimeTabId(ref, "tab-1");
    const { container } = mountBrowserTab({ tabId: "tab-1", visible: true });

    const unreachable = container.querySelector<HTMLElement>("[data-preview-unreachable]");
    expect(unreachable).not.toBeNull();
    expect(unreachable!.textContent).toContain("This site can’t be reached");
    expect(unreachable!.textContent).toContain("localhost:4173");
    expect(unreachable!.textContent).toContain("Connection refused");

    // BrowserSurfaceSlot receives visible={false} while unreachable so raw Chromium error stays hidden.
    expect(useBrowserSurfaceStore.getState().byTabId[runtimeTabId]?.visible ?? false).toBe(false);

    const reloadBtn = [...unreachable!.querySelectorAll<HTMLButtonElement>("button")].find(
      (btn) => btn.textContent?.trim() === "Reload",
    );
    expect(reloadBtn).toBeTruthy();
    act(() => {
      reloadBtn!.click();
    });
    expect(bridgeCalls).toContainEqual(["refresh", runtimeTabId]);
  });

  it("asks for a page refused without a sandbox again, instead of reloading the page before it", () => {
    seedLoadedTab("tab-1", {
      navStatus: { _tag: "LoadFailed", url: "https://example.com/next", title: "", code: -20, description: SANDBOX_OFF_ERROR },
    });
    const runtimeTabId = goat2RuntimeTabId(ref, "tab-1");
    const { container } = mountBrowserTab({ tabId: "tab-1", visible: true });
    const unreachable = container.querySelector<HTMLElement>("[data-preview-unreachable]")!;
    expect(unreachable.textContent).toContain("Not opened because the browser sandbox is off");
    const reload = [...unreachable.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.trim() === "Reload")!;
    const before = bridgeCalls.length;
    act(() => reload.click());
    expect(bridgeCalls.slice(before)).toContainEqual(["navigate", runtimeTabId, "https://example.com/next"]);
    expect(bridgeCalls.slice(before)).not.toContainEqual(["refresh", runtimeTabId]);
  });

  it("advances auto-retry backoff across V1BrowserTab LoadFailed -> Loading -> LoadFailed transitions and resets on Success", () => {
    vi.useFakeTimers();
    try {
      const failedNav = {
        _tag: "LoadFailed" as const,
        url: "http://localhost:4173/",
        title: "",
        code: -102,
        description: "ERR_CONNECTION_REFUSED",
      };
      seedLoadedTab("tab-retry", { navStatus: failedNav });
      const runtimeTabId = goat2RuntimeTabId(ref, "tab-retry");
      const { container } = mountBrowserTab({ tabId: "tab-retry", visible: true });

      const refreshCount = () =>
        bridgeCalls.filter(([method, id]) => method === "refresh" && id === runtimeTabId).length;

      expect(container.querySelector('[data-preview-auto-retry-status="server"]')).not.toBeNull();
      expect(refreshCount()).toBe(0);

      // Attempt 1 fires after 1000ms.
      act(() => vi.advanceTimersByTime(1000));
      expect(refreshCount()).toBe(1);

      // Simulate reload -> Loading (unmounts PreviewUnreachable) -> LoadFailed again.
      act(() => {
        seedLoadedTab("tab-retry", {
          navStatus: { _tag: "Loading", url: "http://localhost:4173/", title: "" },
          loading: true,
        });
      });
      expect(container.querySelector("[data-preview-unreachable]")).toBeNull();
      act(() => {
        seedLoadedTab("tab-retry", { navStatus: failedNav, loading: false });
      });

      // Attempt 2 fires after 1000ms.
      act(() => vi.advanceTimersByTime(1000));
      expect(refreshCount()).toBe(2);

      // Simulate reload -> Loading -> LoadFailed again -> Attempt 3 must wait 2000ms.
      act(() => {
        seedLoadedTab("tab-retry", {
          navStatus: { _tag: "Loading", url: "http://localhost:4173/", title: "" },
          loading: true,
        });
      });
      act(() => {
        seedLoadedTab("tab-retry", { navStatus: failedNav, loading: false });
      });
      act(() => vi.advanceTimersByTime(1999));
      expect(refreshCount()).toBe(2);
      act(() => vi.advanceTimersByTime(1));
      expect(refreshCount()).toBe(3);

      // Reaching Success resets persisted backoff so a subsequent failure retries at 1000ms again.
      act(() => {
        seedLoadedTab("tab-retry", {
          navStatus: { _tag: "Success", url: "http://localhost:4173/", title: "Ready" },
          loading: false,
        });
      });
      act(() => {
        seedLoadedTab("tab-retry", { navStatus: failedNav, loading: false });
      });
      act(() => vi.advanceTimersByTime(1000));
      expect(refreshCount()).toBe(4);
    } finally {
      vi.useRealTimers();
    }
  });

  it("shows the level with minus, plus and reset in the toolbar only while the page is not at 100%", () => {
    seedLoadedTab("tab-1", { zoomFactor: 1 });
    const runtimeTabId = goat2RuntimeTabId(ref, "tab-1");
    const { container } = mountBrowserTab({ tabId: "tab-1", visible: true });
    const control = () => container.querySelector("[data-panel-zoom]");
    expect(control()).toBeNull();
    act(() => seedLoadedTab("tab-1", { zoomFactor: 1.25 }));
    expect(control()?.querySelector("[data-panel-zoom-level]")?.textContent).toBe("125%");
    act(() => {
      for (const selector of ["[data-panel-zoom-step='in']", "[data-panel-zoom-step='out']", "[data-panel-zoom-level]"]) {
        control()?.querySelector<HTMLButtonElement>(selector)?.click();
      }
    });
    expect(bridgeCalls.filter(([name]) => /zoom/i.test(String(name)))).toEqual([["zoomIn", runtimeTabId], ["zoomOut", runtimeTabId], ["resetZoom", runtimeTabId]]);
    act(() => seedLoadedTab("tab-1", { zoomFactor: 1 }));
    expect(control()).toBeNull();
  });

  it("ignores a zoom meant for another visible Browser tab, from the app and from inside a page", () => {
    seedLoadedTab("tab-1");
    const runtimeTabId = goat2RuntimeTabId(ref, "tab-1");
    const { container } = mountBrowserTab({ tabId: "tab-1", visible: true });
    expect(container.querySelector("[data-preview-view]")?.getAttribute("data-browser-runtime-tab")).toBe(runtimeTabId);
    const zooms = () => bridgeCalls.filter(([name]) => name === "zoomIn").length;
    act(() => dispatchPreviewAction("zoom-in", "another-tab"));
    expect(zooms()).toBe(0);
    act(() => dispatchPreviewAction("zoom-in", runtimeTabId));
    expect(zooms()).toBe(1);
    const focusPage = (tab: string) => {
      const page = document.createElement("div");
      page.setAttribute("data-preview-viewport", tab);
      page.innerHTML = "<webview tabindex='0'></webview>";
      document.body.append(page);
      cleanups.push(() => page.remove());
      page.querySelector<HTMLElement>("webview")?.focus();
    };
    focusPage("another-tab");
    act(() => emitMenuAction("preview.zoomIn"));
    expect(zooms()).toBe(1);
    focusPage(runtimeTabId);
    act(() => emitMenuAction("preview.zoomIn"));
    expect(zooms()).toBe(2);
  });

  it("shows ZoomIndicator when desktopOverlay zoomFactor changes", () => {
    seedLoadedTab("tab-1", { zoomFactor: 1 });
    const { container } = mountBrowserTab({ tabId: "tab-1", visible: true });

    const indicator = () => container.querySelector<HTMLElement>("[data-preview-zoom-indicator]");
    expect(indicator()?.getAttribute("aria-hidden")).toBe("true");

    act(() => {
      seedLoadedTab("tab-1", { zoomFactor: 1.25 });
    });
    expect(indicator()?.getAttribute("aria-hidden")).toBe("false");
    expect(indicator()?.textContent).toBe("125%");
  });

  it("records browser history visits on URL submit", async () => {
    seedLoadedTab("tab-1");
    const { container } = mountBrowserTab({ tabId: "tab-1", visible: true });

    const form = container.querySelector("form")!;
    const input = container.querySelector<HTMLInputElement>("[data-preview-url-input]")!;
    const nativeSetter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    await act(async () => {
      nativeSetter?.call(input, "https://docs.example.com/guide");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      await Promise.resolve();
    });

    const recent = useBrowserHistoryStore.getState().byThreadKey[scopedThreadKey(ref)] ?? [];
    expect(recent.map((entry) => entry.url)).toContain(
      "https://docs.example.com/guide",
    );
  });

  it("keeps browser:new chrome controls minimal with Ask last until a tab is created", () => {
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
          <V1BrowserTab threadRef={ref} tabId={null} visible surfaces={[]} onAsk={() => undefined} />
        </V1Boundary>,
      );
    });
    const row = container.querySelector<HTMLElement>("[data-surface-subheader]")!;
    const controls = [...row.querySelectorAll<HTMLElement>("button, input")].filter(
      (control) => control.getAttribute("aria-hidden") !== "true",
    );
    expect(
      controls.map((control) => control.getAttribute("aria-label") ?? control.textContent?.trim()),
    ).toEqual(["Back", "Forward", "Refresh", "Search or enter URL", "Ask"]);
  });
});

describe("lifted desktop bridge consumers", () => {
  it("useBrowserLayoutZoomFactor reads window.goat2Desktop.getWindowZoomFactor", () => {
    windowZoomFactor = 1.5;
    let computed = 0;
    function Probe() {
      computed = useBrowserLayoutZoomFactor(1.5);
      return null;
    }
    const el = document.createElement("div");
    document.body.append(el);
    const root = createRoot(el);
    cleanups.push(() => {
      act(() => root.unmount());
      el.remove();
    });
    act(() => root.render(<Probe />));
    expect(computed).toBe(1);
  });

  it("useRightPanelNewShortcut opens the menu on window.goat2Desktop.onMenuAction('rightPanel.new')", () => {
    let menuOpen = false;
    function Probe() {
      const refBtn = { current: null };
      const state = useRightPanelNewShortcut(
        {
          open: true,
          keybindings: DEFAULT_RESOLVED_KEYBINDINGS,
          getShortcutContext: () => ({
            terminalFocus: false,
            terminalOpen: false,
            previewFocus: false,
            previewOpen: false,
            isWeb: false,
            isDesktop: true,
          }),
        },
        [{ available: true }],
        refBtn,
      );
      menuOpen = state.addSurfaceMenuOpen;
      return null;
    }
    const el = document.createElement("div");
    document.body.append(el);
    const root = createRoot(el);
    cleanups.push(() => {
      act(() => root.unmount());
      el.remove();
    });
    act(() => root.render(<Probe />));
    expect(menuOpen).toBe(false);
    act(() => emitMenuAction("rightPanel.new"));
    expect(menuOpen).toBe(true);
  });
});
