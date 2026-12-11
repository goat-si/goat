// @vitest-environment jsdom
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type StateListener = (tabId: string, state: Record<string, unknown>) => void;

const mocks = vi.hoisted(() => ({
  listeners: new Set<StateListener>(),
}));

vi.mock("~/components/preview/previewBridge", () => ({
  previewBridge: {
    createTab: vi.fn(async () => undefined),
    closeTab: vi.fn(async () => undefined),
    registerWebview: vi.fn(async () => undefined),
    setShown: vi.fn(async () => undefined),
    onStateChange: (fn: StateListener) => {
      mocks.listeners.add(fn);
      return () => mocks.listeners.delete(fn);
    },
  },
}));

vi.mock("~/components/preview/usePreviewBridge", () => ({
  usePreviewBridge: () => undefined,
}));

vi.mock("~/hooks/useSettings", () => ({
  useClientSettingsHydrated: () => true,
}));

vi.mock("~/hooks/useViewportSize", () => ({
  useViewportSize: () => ({ width: 1280, height: 800 }),
}));

vi.mock("~/i18n/index", () => ({
  useWebT: () => (key: string) => key,
}));

vi.mock("./browserRecording", () => ({
  useActiveBrowserRecordingTabIds: () => new Set<string>(),
}));

vi.mock("./previewWebviewConfigState", () => ({
  usePreviewWebviewConfig: () => ({
    partition: "persist:goat2-browser",
    webPreferences: "contextIsolation=yes",
    preloadUrl: null,
  }),
}));

vi.mock("./useBrowserLayoutZoomFactor", () => ({
  useBrowserLayoutZoomFactor: (z: number) => z,
}));

vi.mock("./desktopTabLifetime", () => ({
  POSTER_PAINT_TIMEOUT_MS: 500,
  acquireDesktopTab: () => ({
    ready: Promise.resolve(),
    requestWarmth: () => undefined,
    hibernate: async () => false,
    isHibernated: () => false,
    hasReservation: () => false,
    release: () => undefined,
  }),
  withDesktopTab: (_id: string, fn: () => unknown) => fn(),
}));

import { HostedBrowserWebview } from "./HostedBrowserWebview";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

beforeEach(() => {
  if (typeof HTMLElement.prototype.scrollTo !== "function") {
    HTMLElement.prototype.scrollTo = () => undefined;
  }
});

afterEach(() => {
  mocks.listeners.clear();
});

describe("HostedBrowserWebview agentActive renderingActive (B021/B061)", () => {
  it("keeps hidden agent <webview> in 0.001-opacity on-screen renderingActive mode while agentActive is true and suspends when false", async () => {
    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const runtimeTabId = "env-1:thr-1:tab-1";
    try {
      await act(async () => {
        root.render(
          <HostedBrowserWebview
            threadRef={{ environmentId: EnvironmentId.make("env-1"), threadId: ThreadId.make("thr-1") }}
            tabId="tab-1"
            runtimeTabId={runtimeTabId}
            initialUrl="https://example.com/"
            viewport={{ _tag: "freeform", width: 1280, height: 800 }}
            fixedAgentViewport
            pictureInPicture={false}
            profileId={undefined}
            zoomFactor={1}
          />,
        );
      });

      const webview = container.querySelector("webview") as (HTMLElement & { getWebContentsId?: () => number }) | null;
      expect(webview).not.toBeNull();
      webview!.getWebContentsId = () => 501;

      await act(async () => {
        webview!.dispatchEvent(new Event("did-attach"));
        await Promise.resolve();
        await Promise.resolve();
      });

      const wrapper = container.querySelector<HTMLElement>(`[data-preview-viewport="${runtimeTabId}"]`);
      expect(wrapper).not.toBeNull();
      expect(wrapper!.dataset.previewRendering).toBe("suspended");

      const baseState = {
        tabId: runtimeTabId,
        webContentsId: 501,
        navStatus: { kind: "Success", url: "https://example.com/", title: "Example" },
        canGoBack: false,
        canGoForward: false,
        zoomFactor: 1,
        pictureInPicture: false,
        colorScheme: "system",
        audioMuted: false,
        audible: false,
        controller: "none",
        capturing: false,
        updatedAt: new Date().toISOString(),
      };

      // Agent step starts -> agentActive=true -> renderingActive becomes active (left: 0, top: 0, opacity: 0.001)
      await act(async () => {
        for (const listener of mocks.listeners) {
          listener(runtimeTabId, { ...baseState, agentActive: true });
        }
      });
      expect(wrapper!.dataset.previewRendering).toBe("active");
      expect(wrapper!.style.left).toBe("0px");
      expect(wrapper!.style.top).toBe("0px");
      expect(Number(wrapper!.style.opacity)).toBeGreaterThan(0);
      expect(Number(wrapper!.style.opacity)).toBeLessThan(0.01);

      // Post-step grace expires -> agentActive=false -> returns to suspended offscreen mode for idle hibernation
      await act(async () => {
        for (const listener of mocks.listeners) {
          listener(runtimeTabId, { ...baseState, agentActive: false });
        }
      });
      expect(wrapper!.dataset.previewRendering).toBe("suspended");
      expect(wrapper!.style.left).toBe("-100000px");
    } finally {
      await act(async () => root.unmount());
      container.remove();
    }
  });
});
