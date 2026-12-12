// Unit tests for the INTERIM per-thread Browser tab registry (seam/previewStateStore.ts, P3-B slice 1): what is kept on
// this device (tabId, url, title, favicon), what stays in the app session (desktop state, viewport), and v1's
// applyPreviewDesktopState rule feeding it.
import { EnvironmentId, ThreadId, type ScopedThreadRef } from "@goat2/contracts";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { DesktopPreviewOverlay } from "./previewStateStore";

class MemoryStorage {
  readonly items = new Map<string, string>();
  getItem(key: string) {
    return this.items.get(key) ?? null;
  }
  setItem(key: string, value: string) {
    this.items.set(key, value);
  }
  removeItem(key: string) {
    this.items.delete(key);
  }
}

const ref: ScopedThreadRef = { environmentId: EnvironmentId.make("goat2-local"), threadId: ThreadId.make("thread-1") };
const other: ScopedThreadRef = { environmentId: EnvironmentId.make("goat2-local"), threadId: ThreadId.make("thread-2") };

function overlay(navStatus: DesktopPreviewOverlay["navStatus"], extra: Partial<DesktopPreviewOverlay> = {}): DesktopPreviewOverlay {
  return {
    hasWebContents: true,
    unresponsive: false,
    responsivenessKnown: true,
    capturing: false,
    captureKnown: true,
    navStatus,
    canGoBack: false,
    canGoForward: false,
    loading: navStatus._tag === "Loading",
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller: "none",
    favicon: null,
    ...extra,
  };
}

let storage: MemoryStorage;
async function loadStore() {
  vi.resetModules();
  return import("./previewStateStore");
}

beforeEach(() => {
  storage = new MemoryStorage();
  vi.stubGlobal("localStorage", storage);
});
afterEach(() => {
  vi.unstubAllGlobals();
});

describe("Browser tab registry", () => {
  it("records the page the desktop reports and keeps only the tab list on this device", async () => {
    const store = await loadStore();
    store.openGoat2BrowserTab(ref, "tab-a", "https://example.com/");
    const favicon = { dataUrl: "data:image/png;base64,AA==", pageUrl: "https://example.com/", capturedAt: 1 };
    store.applyPreviewDesktopState(
      ref,
      "tab-a",
      overlay({ _tag: "Success", url: "https://example.com/docs", title: "Example Docs" }, { favicon, zoomFactor: 1.25 }),
    );

    const thread = store.readGoat2ThreadBrowser(ref);
    expect(thread.tabs["tab-a"]).toEqual({ tabId: "tab-a", url: "https://example.com/docs", title: "Example Docs", favicon });
    expect(thread.desktopByTabId["tab-a"]?.zoomFactor).toBe(1.25);
    expect(store.readGoat2ThreadBrowser(other).tabs).toEqual({});

    const saved = JSON.parse(storage.getItem(store.GOAT2_BROWSER_TABS_STORAGE_KEY) ?? "null");
    expect(Object.values(saved.state.byThreadKey)).toEqual([
      { tabs: { "tab-a": { tabId: "tab-a", url: "https://example.com/docs", title: "Example Docs", favicon } } },
    ]);
  });

  it("restores saved tabs without live desktop state and drops malformed entries", async () => {
    const first = await loadStore();
    first.openGoat2BrowserTab(ref, "tab-a", "https://example.com/");
    first.applyPreviewDesktopState(ref, "tab-a", overlay({ _tag: "Success", url: "https://example.com/", title: "Example" }));
    const saved = JSON.parse(storage.getItem(first.GOAT2_BROWSER_TABS_STORAGE_KEY)!);
    const threadKey = Object.keys(saved.state.byThreadKey)[0]!;
    saved.state.byThreadKey[threadKey].tabs.broken = { tabId: "other", url: 3 };
    storage.setItem(first.GOAT2_BROWSER_TABS_STORAGE_KEY, JSON.stringify(saved));

    const second = await loadStore();
    const thread = second.readGoat2ThreadBrowser(ref);
    expect(Object.keys(thread.tabs)).toEqual(["tab-a"]);
    expect(thread.tabs["tab-a"]?.title).toBe("Example");
    expect(thread.desktopByTabId).toEqual({});
  });

  it("rewrites previously persisted addresses without URL userinfo", async () => {
    const first = await loadStore();
    const key = first.GOAT2_BROWSER_TABS_STORAGE_KEY;
    const destination = "https://example.test/page";
    first.openGoat2BrowserTab(ref, "tab-a", destination);
    const saved = JSON.parse(storage.getItem(key)!);
    const threadKey = Object.keys(saved.state.byThreadKey)[0]!;
    const input = new URL(destination);
    input.username = "fixture-user";
    input.password = "fixture-password";
    saved.version = 1;
    saved.state.byThreadKey[threadKey].tabs["tab-a"].url = input.href;
    storage.setItem(key, JSON.stringify(saved));

    const second = await loadStore();
    expect(second.readGoat2ThreadBrowser(ref).tabs["tab-a"]?.url === destination).toBe(true);
    expect(JSON.parse(storage.getItem(key)!).state.byThreadKey[threadKey].tabs["tab-a"].url === destination)
      .toBe(true);
  });

  it("keeps the last title through a navigation that has none yet and drops a favicon from another origin", async () => {
    const store = await loadStore();
    store.openGoat2BrowserTab(ref, "tab-a", null);
    const favicon = { dataUrl: "data:image/png;base64,AA==", pageUrl: "https://a.test/", capturedAt: 1 };
    store.applyPreviewDesktopState(ref, "tab-a", overlay({ _tag: "Success", url: "https://a.test/", title: "A" }, { favicon }));
    store.applyPreviewDesktopState(ref, "tab-a", overlay({ _tag: "Loading", url: "https://a.test/", title: "" }));
    expect(store.readGoat2ThreadBrowser(ref).tabs["tab-a"]).toMatchObject({ title: "A", favicon });
    store.applyPreviewDesktopState(ref, "tab-a", overlay({ _tag: "Loading", url: "https://b.test/", title: "" }));
    expect(store.readGoat2ThreadBrowser(ref).tabs["tab-a"]).toMatchObject({ url: "https://b.test/", title: null, favicon: null });
  });

  it("ignores desktop state for a tab it does not keep and removes closed tabs with their session state", async () => {
    const store = await loadStore();
    store.applyPreviewDesktopState(ref, "ghost", overlay({ _tag: "Success", url: "https://x.test/", title: "X" }));
    expect(store.readGoat2ThreadBrowser(ref).tabs).toEqual({});

    store.openGoat2BrowserTab(ref, "tab-a", "https://a.test/");
    store.openGoat2BrowserTab(ref, "tab-b", "https://b.test/");
    store.setGoat2BrowserTabViewport(ref, "tab-a", { _tag: "freeform", width: 800, height: 600 });
    store.applyPreviewDesktopState(ref, "tab-a", overlay({ _tag: "Success", url: "https://a.test/", title: "A" }));
    const threadKey = Object.keys(store.useGoat2BrowserTabsStore.getState().byThreadKey)[0]!;
    store.removeGoat2BrowserTabs(threadKey, ["tab-a", "ghost"]);
    const thread = store.readGoat2ThreadBrowser(ref);
    expect(Object.keys(thread.tabs)).toEqual(["tab-b"]);
    expect(thread.desktopByTabId).toEqual({});
    expect(thread.viewportByTabId).toEqual({});
  });

  it("gives the tab frame v1's snapshot: the desktop's navigation over the kept page", async () => {
    const store = await loadStore();
    const tab = { tabId: "tab-a", url: "https://a.test/", title: "Kept", favicon: null };
    expect(store.goat2PreviewSnapshot("thread-1", tab, null, undefined).navStatus).toEqual({
      _tag: "Success",
      url: "https://a.test/",
      title: "Kept",
    });
    const live = overlay({ _tag: "Loading", url: "https://a.test/next", title: "" }, { canGoBack: true });
    const snapshot = store.goat2PreviewSnapshot("thread-1", tab, live, undefined);
    expect(snapshot.navStatus).toEqual({ _tag: "Loading", url: "https://a.test/next", title: "" });
    expect(snapshot.canGoBack).toBe(true);
    expect(store.goat2PreviewSnapshot("thread-1", { ...tab, url: null }, null, undefined).navStatus).toEqual({ _tag: "Idle" });
  });

  it("persists and rehydrates explicit runtimeTabId across reloads and rejects non-string runtimeTabId (FA-P1-3)", async () => {
    const first = await loadStore();
    const explicitRuntimeId = JSON.stringify(["node-abc", "thread-1", null, "agent-tab"]);
    first.openGoat2BrowserTab(ref, "agent-tab", "https://agent.example.test/", explicitRuntimeId);

    const saved = JSON.parse(storage.getItem(first.GOAT2_BROWSER_TABS_STORAGE_KEY)!);
    const threadKey = Object.keys(saved.state.byThreadKey)[0]!;
    expect(saved.state.byThreadKey[threadKey].tabs["agent-tab"]?.runtimeTabId).toBe(explicitRuntimeId);

    // Inject malformed runtimeTabId alongside valid tab -> malformed entry is rejected on rehydrate.
    saved.state.byThreadKey[threadKey].tabs.bad = {
      tabId: "bad",
      url: "https://bad.test/",
      title: null,
      favicon: null,
      runtimeTabId: 42,
    };
    storage.setItem(first.GOAT2_BROWSER_TABS_STORAGE_KEY, JSON.stringify(saved));

    const second = await loadStore();
    const restored = second.readGoat2ThreadBrowser(ref);
    expect(restored.tabs["agent-tab"]?.runtimeTabId).toBe(explicitRuntimeId);
    expect(restored.tabs.bad).toBeUndefined();
  });
});
