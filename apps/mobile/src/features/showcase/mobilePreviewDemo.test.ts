// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import {
  dismissMobileDemoInboxItem,
  getMobilePreviewDemoState,
  isMobilePreviewDemoAllowed,
  parseDemoDeepLink,
  parseDemoSceneSpec,
  setMobilePreviewDemoState,
  useMobilePreviewDemoState,
} from "./mobilePreviewDemo";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

function DemoStateProbe() {
  const state = useMobilePreviewDemoState();
  return createElement("div", {
    "data-testid": "demo-probe",
    "data-enabled": String(state.enabled),
    "data-now-count": String(state.nowCards.length),
    "data-bot-count": String(state.bots.length),
    "data-inbox-count": String(state.inbox.length),
    "data-thread-count": String(state.threads.length),
  });
}

describe("mobilePreviewDemo strict production gating", () => {
  const originalShowcase = process.env.EXPO_PUBLIC_SHOWCASE;

  afterEach(() => {
    vi.stubGlobal("__DEV__", true);
    setMobilePreviewDemoState(null);
    vi.unstubAllGlobals();
    if (originalShowcase === undefined) {
      delete process.env.EXPO_PUBLIC_SHOWCASE;
    } else {
      process.env.EXPO_PUBLIC_SHOWCASE = originalShowcase;
    }
  });

  it("stays strictly inactive in production even if setters or parsers are called", () => {
    vi.stubGlobal("__DEV__", false);
    delete process.env.EXPO_PUBLIC_SHOWCASE;

    expect(isMobilePreviewDemoAllowed()).toBe(false);
    expect(parseDemoSceneSpec("demo:bots")).toBeNull();
    expect(parseDemoDeepLink("goat2-dev://demo?tab=threads")).toBeNull();

    setMobilePreviewDemoState({ librarySegment: "files" });
    const state = getMobilePreviewDemoState();
    expect(state.enabled).toBe(false);
    expect(state.nowCards).toEqual([]);
    expect(state.bots).toEqual([]);
    expect(state.inbox).toEqual([]);
    expect(state.threads).toEqual([]);
  });

  it("returns inactive state from getter and hook whenever demo is disallowed even if state was previously populated", () => {
    // Populate while __DEV__ is true
    vi.stubGlobal("__DEV__", true);
    delete process.env.EXPO_PUBLIC_SHOWCASE;
    setMobilePreviewDemoState({});
    expect(getMobilePreviewDemoState().enabled).toBe(true);
    const prevInboxCount = getMobilePreviewDemoState().inbox.length;
    expect(prevInboxCount).toBeGreaterThan(0);

    // Flip to production (__DEV__ = false, EXPO_PUBLIC_SHOWCASE unset)
    vi.stubGlobal("__DEV__", false);
    expect(isMobilePreviewDemoAllowed()).toBe(false);

    // Getter must immediately return inactive state
    const prodState = getMobilePreviewDemoState();
    expect(prodState.enabled).toBe(false);
    expect(prodState.nowCards).toEqual([]);
    expect(prodState.bots).toEqual([]);
    expect(prodState.inbox).toEqual([]);
    expect(prodState.threads).toEqual([]);

    // Hook must also return inactive state
    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(createElement(DemoStateProbe));
    });
    const probe = host.querySelector('[data-testid="demo-probe"]');
    expect(probe?.getAttribute("data-enabled")).toBe("false");
    expect(probe?.getAttribute("data-now-count")).toBe("0");
    expect(probe?.getAttribute("data-bot-count")).toBe("0");
    expect(probe?.getAttribute("data-inbox-count")).toBe("0");
    expect(probe?.getAttribute("data-thread-count")).toBe("0");
    act(() => {
      root.unmount();
    });

    // dismissMobileDemoInboxItem must be a no-op while disallowed
    dismissMobileDemoInboxItem("inbox-approval-1");
    vi.stubGlobal("__DEV__", true);
    expect(getMobilePreviewDemoState().inbox.length).toBe(prevInboxCount);
  });

  it("allows demo state when EXPO_PUBLIC_SHOWCASE is 1 even if __DEV__ is false", () => {
    vi.stubGlobal("__DEV__", false);
    process.env.EXPO_PUBLIC_SHOWCASE = "1";

    expect(isMobilePreviewDemoAllowed()).toBe(true);
    expect(parseDemoSceneSpec("demo:library:files")).toEqual({
      tab: "library",
      empty: false,
      accountMenuOpen: false,
      librarySegment: "files",
    });

    setMobilePreviewDemoState({ librarySegment: "files" });
    expect(getMobilePreviewDemoState().enabled).toBe(true);
    expect(getMobilePreviewDemoState().librarySegment).toBe("files");
  });
});
