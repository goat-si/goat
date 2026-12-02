// @vitest-environment jsdom
import type { DesktopPreviewFindResult } from "@goat/contracts";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const findResultListeners = new Set<(event: DesktopPreviewFindResult) => void>();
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
  getPreviewConfig: async (environmentId: string, profileId?: string) => {
    bridgeCalls.push(["getPreviewConfig", environmentId, profileId]);
    return {
      partition: profileId ? `persist:goat2-profile-${profileId}` : "persist:goat2-browser",
      webPreferences: "sandbox=yes",
    };
  },
  onStateChange: () => () => undefined,
  onOpenLink: () => () => undefined,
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
const { acquireBrowserSurface } = await import("../../../browser/browserSurfaceStore");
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
  bridgeCalls.length = 0;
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
