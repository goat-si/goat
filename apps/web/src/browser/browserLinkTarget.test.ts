import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import { AsyncResult } from "effect/reactivity";

const { memoryStorage, fakeLocalStorage } = vi.hoisted(() => {
  const memoryStorage = new Map<string, string>();
  const fakeLocalStorage = {
    getItem: (key: string) => memoryStorage.get(key) ?? null,
    setItem: (key: string, value: string) => { memoryStorage.set(key, value); },
    removeItem: (key: string) => { memoryStorage.delete(key); },
    clear: () => { memoryStorage.clear(); },
    key: (index: number) => [...memoryStorage.keys()][index] ?? null,
    get length() { return memoryStorage.size; },
  };
  Object.defineProperty(globalThis, "localStorage", { value: fakeLocalStorage, configurable: true, writable: true });
  return { memoryStorage, fakeLocalStorage };
});

import { canOpenLinksInApp, resolveLinkTarget } from "./browserLinkTarget";
import { isPreviewAvailableFor } from "./previewRuntime";
import { openUrlInPreview } from "./openFileInPreview";
import { readGoat2ThreadBrowser, useGoat2BrowserTabsStore } from "../previewStateStore";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";

const envId = EnvironmentId.make("goat2-local");
const threadRef = scopeThreadRef(envId, ThreadId.make("t-preview-test"));

function setMockWindow(preview: unknown) {
  const prev = Object.getOwnPropertyDescriptor(globalThis, "window");
  Object.defineProperty(globalThis, "window", {
    value: preview === undefined ? { localStorage: fakeLocalStorage } : { localStorage: fakeLocalStorage, goat2Desktop: { preview } },
    configurable: true,
    writable: true,
  });
  return () => {
    if (prev) Object.defineProperty(globalThis, "window", prev);
    else delete (globalThis as { window?: unknown }).window;
  };
}

afterEach(() => {
  memoryStorage.clear();
  useGoat2BrowserTabsStore.setState({ byThreadKey: {} });
  useRightPanelStore.setState({ byThreadKey: {} });
});

describe("browserLinkTarget + previewRuntime (P3-B desktop bridge)", () => {
  it("reports preview availability based on window.goat2Desktop.preview", () => {
    const restoreAbsent = setMockWindow(undefined);
    try {
      expect(isPreviewAvailableFor(envId)).toBe(false);
      expect(canOpenLinksInApp(threadRef)).toBe(false);
    } finally {
      restoreAbsent();
    }

    const restorePresent = setMockWindow({ navigate: async () => {} });
    try {
      expect(isPreviewAvailableFor(envId)).toBe(true);
      expect(canOpenLinksInApp(threadRef)).toBe(true);
      expect(canOpenLinksInApp(null)).toBe(false);
    } finally {
      restorePresent();
    }
  });

  it("resolves link target honoring preference, modifiers, availability, and URL safety", () => {
    const plain = { metaKey: false, ctrlKey: false, button: 0 };
    expect(resolveLinkTarget({ url: "https://example.com", event: plain, preference: "app", canOpenInApp: true })).toBe("app");
    expect(resolveLinkTarget({ url: "https://example.com", event: plain, preference: "system", canOpenInApp: true })).toBe("system");
    expect(resolveLinkTarget({ url: "https://example.com", event: plain, preference: "app", canOpenInApp: false })).toBe("system");
    expect(resolveLinkTarget({ url: "https://example.com", event: { metaKey: true, ctrlKey: false }, preference: "app", canOpenInApp: true })).toBe("system");
    expect(resolveLinkTarget({ url: "https://example.com", event: { metaKey: false, ctrlKey: true }, preference: "app", canOpenInApp: true })).toBe("system");
    expect(resolveLinkTarget({ url: "https://example.com", event: { metaKey: false, ctrlKey: false, button: 1 }, preference: "app", canOpenInApp: true })).toBe("system");
    expect(resolveLinkTarget({ url: "mailto:test@example.com", event: plain, preference: "app", canOpenInApp: true })).toBe("system");
  });

  it("opens a Browser tab in GOAT 2 right panel when desktop preview bridge is available", async () => {
    const restoreAbsent = setMockWindow(undefined);
    try {
      const failed = await openUrlInPreview({ threadRef, url: "https://example.com" });
      expect(AsyncResult.isFailure(failed)).toBe(true);
    } finally {
      restoreAbsent();
    }

    const restorePresent = setMockWindow({ navigate: async () => {} });
    try {
      const ok = await openUrlInPreview({ threadRef, url: "https://example.com" });
      expect(AsyncResult.isSuccess(ok)).toBe(true);
      const tabs = Object.values(readGoat2ThreadBrowser(threadRef).tabs);
      expect(tabs).toHaveLength(1);
      expect(tabs[0]!.url).toBe("https://example.com");
      const panel = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, threadRef);
      expect(panel.isOpen).toBe(true);
      expect(panel.activeSurfaceId).toBe(`browser:${tabs[0]!.tabId}`);

      // Defense-in-depth: non-http(s) URLs are rejected even when preview bridge is available.
      const badScheme = await openUrlInPreview({ threadRef, url: "javascript:alert(1)" });
      expect(AsyncResult.isFailure(badScheme)).toBe(true);
      const fileScheme = await openUrlInPreview({ threadRef, url: "file:///etc/passwd" });
      expect(AsyncResult.isFailure(fileScheme)).toBe(true);
    } finally {
      restorePresent();
    }
  });
});
