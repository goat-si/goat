import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import { AsyncResult } from "effect/reactivity";

const { memoryStorage, fakeLocalStorage } = vi.hoisted(() => {
  const memoryStorage = new Map<string, string>();
  const fakeLocalStorage = {
    getItem: (key: string) => memoryStorage.get(key) ?? null,
    setItem: (key: string, value: string) => {
      memoryStorage.set(key, value);
    },
    removeItem: (key: string) => {
      memoryStorage.delete(key);
    },
    clear: () => {
      memoryStorage.clear();
    },
    key: (index: number) => [...memoryStorage.keys()][index] ?? null,
    get length() {
      return memoryStorage.size;
    },
  };
  Object.defineProperty(globalThis, "localStorage", {
    value: fakeLocalStorage,
    configurable: true,
    writable: true,
  });
  return { memoryStorage, fakeLocalStorage };
});

import { openFileInPreview } from "./openFileInPreview";
import { readGoat2ThreadBrowser, useGoat2BrowserTabsStore } from "../previewStateStore";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";

const envId = EnvironmentId.make("goat2-local");
const threadRef = scopeThreadRef(envId, ThreadId.make("t-local-file-preview"));
const VALID_TOKEN = "0123456789abcdef".repeat(3);

function setMockWindow(preview: unknown) {
  const prev = Object.getOwnPropertyDescriptor(globalThis, "window");
  Object.defineProperty(globalThis, "window", {
    value:
      preview === undefined
        ? { localStorage: fakeLocalStorage }
        : { localStorage: fakeLocalStorage, goat2Desktop: { preview } },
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

describe("openFileInPreview (U-25 isolated local file preview)", () => {
  it("fails closed when the desktop bridge or createLocalFilePreviewUrl is absent", async () => {
    const restoreAbsent = setMockWindow(undefined);
    try {
      const res = await openFileInPreview({ threadRef, filePath: "/tmp/index.html" });
      expect(AsyncResult.isFailure(res)).toBe(true);
    } finally {
      restoreAbsent();
    }

    const restoreOldBridge = setMockWindow({ navigate: async () => {} });
    try {
      const res = await openFileInPreview({ threadRef, filePath: "/tmp/index.html" });
      expect(AsyncResult.isFailure(res)).toBe(true);
    } finally {
      restoreOldBridge();
    }
  });

  it("opens a Browser tab with the validated goat2-local-preview URL and honors background mode", async () => {
    const createLocalFilePreviewUrl = vi.fn(async () => ({
      url: `goat2-local-preview://${VALID_TOKEN}/docs/index.html#intro`,
    }));
    const restore = setMockWindow({ navigate: async () => {}, createLocalFilePreviewUrl });
    try {
      const ok = await openFileInPreview({
        threadRef,
        filePath: "docs/index.html#intro",
        workspaceRoot: "/workspace/repo",
      });
      expect(AsyncResult.isSuccess(ok)).toBe(true);
      expect(createLocalFilePreviewUrl).toHaveBeenCalledWith({
        filePath: "docs/index.html#intro",
        workspaceRoot: "/workspace/repo",
      });

      const tabs = Object.values(readGoat2ThreadBrowser(threadRef).tabs);
      expect(tabs).toHaveLength(1);
      expect(tabs[0]!.url).toBe(`goat2-local-preview://${VALID_TOKEN}/docs/index.html#intro`);
      const panel = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, threadRef);
      expect(panel.isOpen).toBe(true);
      const firstSurfaceId = panel.activeSurfaceId;
      expect(firstSurfaceId).toBe(`browser:${tabs[0]!.tabId}`);

      // Opening a second file in background preserves the previously active surface.
      createLocalFilePreviewUrl.mockResolvedValueOnce({
        url: `goat2-local-preview://${VALID_TOKEN}/report.pdf#page=2`,
      });
      const bg = await openFileInPreview({
        threadRef,
        filePath: "/workspace/repo/report.pdf#page=2",
        background: true,
      });
      expect(AsyncResult.isSuccess(bg)).toBe(true);
      expect(Object.values(readGoat2ThreadBrowser(threadRef).tabs)).toHaveLength(2);
      const panelAfter = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, threadRef);
      expect(panelAfter.activeSurfaceId).toBe(firstSurfaceId);
    } finally {
      restore();
    }
  });

  it("rejects empty paths, non-local-preview URLs, invalid tokens, and bridge errors", async () => {
    const createLocalFilePreviewUrl = vi.fn();
    const restore = setMockWindow({ navigate: async () => {}, createLocalFilePreviewUrl });
    try {
      const emptyPath = await openFileInPreview({ threadRef, filePath: "   " });
      expect(AsyncResult.isFailure(emptyPath)).toBe(true);
      expect(createLocalFilePreviewUrl).not.toHaveBeenCalled();

      for (const badUrl of [
        "file:///etc/passwd",
        "https://example.com/index.html",
        "goat2-local-preview://not-48-hex/index.html",
        `goat2-local-preview://${"A".repeat(48)}/index.html`,
        `goat2-local-preview://user@${VALID_TOKEN}/index.html`,
        `goat2-local-preview://${VALID_TOKEN}:8080/index.html`,
      ]) {
        createLocalFilePreviewUrl.mockResolvedValueOnce({ url: badUrl });
        const bad = await openFileInPreview({ threadRef, filePath: "/tmp/index.html" });
        expect(AsyncResult.isFailure(bad)).toBe(true);
      }

      createLocalFilePreviewUrl.mockRejectedValueOnce(new Error("Target file resolves outside the workspace root."));
      const rejected = await openFileInPreview({
        threadRef,
        filePath: "../secret.txt",
        workspaceRoot: "/workspace/repo",
      });
      expect(AsyncResult.isFailure(rejected)).toBe(true);
      expect(Object.values(readGoat2ThreadBrowser(threadRef).tabs)).toHaveLength(0);
    } finally {
      restore();
    }
  });
});
