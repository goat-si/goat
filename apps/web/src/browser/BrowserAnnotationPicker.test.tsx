// @vitest-environment jsdom
import type { PreviewAnnotationPayload } from "@goat2/contracts";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  Goat2PreviewAnnotationCapturedEvent,
  Goat2PreviewPickStateEvent,
} from "../components/preview/previewBridge";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const bridgeCalls: Array<[string, ...unknown[]]> = [];
const capturedListeners = new Set<(event: Goat2PreviewAnnotationCapturedEvent) => void>();
const pickStateListeners = new Set<(event: Goat2PreviewPickStateEvent) => void>();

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
  annotation: {
    startPick: recordCall("annotation.startPick"),
    cancelPick: recordCall("annotation.cancelPick"),
    setTheme: recordCall("annotation.setTheme"),
    setSendEnabled: recordCall("annotation.setSendEnabled"),
    onCaptured: (listener: (event: Goat2PreviewAnnotationCapturedEvent) => void) => {
      capturedListeners.add(listener);
      return () => {
        capturedListeners.delete(listener);
      };
    },
    onPickStateChange: (listener: (event: Goat2PreviewPickStateEvent) => void) => {
      pickStateListeners.add(listener);
      return () => {
        pickStateListeners.delete(listener);
      };
    },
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

const { useComposerDraftStore } = await import("../composerDraftStore");
const { V1Boundary } = await import("../V1Boundary");
const {
  applyPreviewDesktopState,
  openGoat2BrowserTab,
  removeGoat2BrowserTabs,
} = await import("../previewStateStore");
const { useRightPanelStore } = await import("../rightPanelStore");
const { rightPanelThreadRef } = await import("../rightPanel/V1ThreadRightPanel");
const { goat2RuntimeTabId } = await import("./Goat2BrowserHost");
const { removeThreadPreviewAnnotations, threadAnnotationTarget } = await import("./threadPreviewAnnotations");
const { V1BrowserTab } = await import("./V1BrowserTab");

const THREAD = "browser-annotation-picker-thread";
const ref = rightPanelThreadRef(THREAD);
const cleanups: Array<() => void> = [];

function seedTab(tabId: string, patch: Partial<Parameters<typeof applyPreviewDesktopState>[2]> = {}) {
  openGoat2BrowserTab(ref, tabId, "https://app.example.test/");
  applyPreviewDesktopState(ref, tabId, {
    hasWebContents: true,
    navStatus: { _tag: "Success", url: "https://app.example.test/", title: "App" },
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
  } as unknown as Parameters<typeof applyPreviewDesktopState>[2]);
}

function makeSampleAnnotation(id = "ann-picked-1"): PreviewAnnotationPayload {
  return {
    id,
    pageUrl: "https://app.example.test/",
    pageTitle: "App",
    comment: "Make header sticky",
    elements: [
      {
        id: "el-1",
        rect: { x: 0, y: 0, width: 320, height: 48 },
        element: {
          pageUrl: "https://app.example.test/",
          pageTitle: "App",
          tagName: "header",
          selector: "header.top",
          htmlPreview: '<header class="top">App</header>',
          componentName: null,
          source: null,
          stack: [],
          styles: "position: relative;",
          pickedAt: "2026-12-02T14:30:00.000Z",
        },
      },
    ],
    regions: [],
    strokes: [],
    styleChanges: [],
    screenshot: {
      dataUrl: "data:image/png;base64,iVBORw0KGgo=",
      width: 320,
      height: 48,
      cropRect: { x: 0, y: 0, width: 320, height: 48 },
    },
    createdAt: "2026-12-02T14:30:00.000Z",
  };
}

function mountTab(tabId: string | null, visible = true) {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  const render = (nextVisible = visible) => {
    act(() => {
      root.render(
        <V1Boundary>
          <V1BrowserTab
            threadRef={ref}
            tabId={tabId}
            visible={nextVisible}
            surfaces={tabId ? [{ id: `browser:${tabId}`, kind: "preview", resourceId: tabId }] : []}
          />
        </V1Boundary>,
      );
    });
  };
  render(visible);
  return { container, render };
}

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  useRightPanelStore.getState().removeThread(ref);
  removeGoat2BrowserTabs(`${ref.environmentId}:${ref.threadId}`, ["tab-pick", "tab-unreachable"]);
  removeThreadPreviewAnnotations(THREAD, ["ann-picked-1", "ann-other"]);
  bridgeCalls.length = 0;
  capturedListeners.clear();
  pickStateListeners.clear();
  vi.restoreAllMocks();
});

describe("V1BrowserTab element picker & page annotation flow", () => {
  it("toggles startPick/cancelPick via toolbar button and attaches captured annotation to thread composer draft", async () => {
    seedTab("tab-pick");
    const runtimeTabId = goat2RuntimeTabId(ref, "tab-pick");
    const { container } = mountTab("tab-pick", true);

    const pickButton = () =>
      container.querySelector<HTMLButtonElement>(
        'button[aria-label="Annotate preview"], button[aria-label="Cancel annotation"]',
      );
    expect(pickButton()).not.toBeNull();
    expect(pickButton()!.disabled).toBe(false);
    expect(pickButton()!.getAttribute("aria-pressed")).toBe("false");

    // Click Annotate -> calls startPick and marks button active.
    await act(async () => {
      pickButton()!.click();
      await Promise.resolve();
    });
    expect(bridgeCalls).toContainEqual([
      "annotation.startPick",
      runtimeTabId,
      { theme: "light", sendEnabled: false },
    ]);
    expect(pickButton()!.getAttribute("aria-pressed")).toBe("true");
    expect(pickButton()!.getAttribute("aria-label")).toBe("Cancel annotation");

    // Clicking again while active cancels picking.
    await act(async () => {
      pickButton()!.click();
      await Promise.resolve();
    });
    expect(bridgeCalls).toContainEqual(["annotation.cancelPick", runtimeTabId]);
    expect(pickButton()!.getAttribute("aria-pressed")).toBe("false");

    // Re-activate and receive a captured annotation from desktop IPC -> stored on composer draft.
    await act(async () => {
      pickButton()!.click();
      await Promise.resolve();
    });
    act(() => {
      // Real desktop AnnotationCapture emits pickState(false) as soon as the guest submits,
      // before awaiting redacted screenshot capture and emitting onCaptured.
      for (const listener of pickStateListeners) {
        listener({ tabId: runtimeTabId, active: false });
      }
      for (const listener of capturedListeners) {
        // Ignored event for a different tab.
        listener({
          tabId: "other-runtime-tab",
          annotation: makeSampleAnnotation("ann-other"),
          submission: "attach",
        });
        // Matching event for this tab.
        listener({
          tabId: runtimeTabId,
          annotation: makeSampleAnnotation("ann-picked-1"),
          submission: "attach",
        });
      }
    });

    expect(pickButton()!.getAttribute("aria-pressed")).toBe("false");
    const draft = useComposerDraftStore.getState().getComposerDraft(threadAnnotationTarget(THREAD));
    expect(draft?.previewAnnotations.map((a) => a.id)).toEqual(["ann-picked-1"]);
    expect(draft?.previewAnnotations[0]?.comment).toBe("Make header sticky");

    // A delayed capture from an earlier pick must not turn off a newly started pick.
    await act(async () => {
      pickButton()!.click();
      await Promise.resolve();
    });
    expect(pickButton()!.getAttribute("aria-pressed")).toBe("true");
    act(() => {
      for (const listener of capturedListeners) {
        listener({
          tabId: runtimeTabId,
          annotation: makeSampleAnnotation("ann-delayed-2"),
          submission: "attach",
        });
      }
    });
    expect(pickButton()!.getAttribute("aria-pressed")).toBe("true");
  });

  it("syncs Escape cancellation from guest and cancels active pick when tab becomes hidden or unreachable", async () => {
    seedTab("tab-pick");
    const runtimeTabId = goat2RuntimeTabId(ref, "tab-pick");
    const { container, render } = mountTab("tab-pick", true);

    const pickButton = () =>
      container.querySelector<HTMLButtonElement>(
        'button[aria-label="Annotate preview"], button[aria-label="Cancel annotation"]',
      )!;

    await act(async () => {
      pickButton().click();
      await Promise.resolve();
    });
    expect(pickButton().getAttribute("aria-pressed")).toBe("true");

    // Guest Escape emits pickState { active: false }.
    act(() => {
      for (const listener of pickStateListeners) {
        listener({ tabId: runtimeTabId, active: false });
      }
    });
    expect(pickButton().getAttribute("aria-pressed")).toBe("false");

    // Re-activate, then hide the tab -> cancelPick is automatically invoked.
    bridgeCalls.length = 0;
    await act(async () => {
      pickButton().click();
      await Promise.resolve();
    });
    render(false);
    expect(bridgeCalls).toContainEqual(["annotation.cancelPick", runtimeTabId]);
  });

  it("disables the Annotate button on unreachable tabs and hides it on browser:new", () => {
    seedTab("tab-unreachable", {
      navStatus: {
        _tag: "LoadFailed",
        url: "http://localhost:4173/",
        title: "",
        code: -102,
        description: "ERR_CONNECTION_REFUSED",
      },
    });
    const { container } = mountTab("tab-unreachable", true);
    const btn = container.querySelector<HTMLButtonElement>('button[aria-label="Annotate preview"]');
    expect(btn).not.toBeNull();
    expect(btn!.disabled).toBe(true);

    const blank = mountTab(null, true);
    expect(blank.container.querySelector('button[aria-label="Annotate preview"]')).toBeNull();
  });
});
