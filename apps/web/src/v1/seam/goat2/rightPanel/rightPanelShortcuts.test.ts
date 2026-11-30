import { afterEach, describe, expect, it, vi } from "vitest";

const { memoryStorage } = vi.hoisted(() => {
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
  return { memoryStorage };
});

import { selectThreadRightPanelState, useRightPanelStore } from "../../../rightPanelStore";
import { closeThreadRightPanelTab, registerThreadSurfaceCloser, rightPanelThreadRef } from "./V1ThreadRightPanel";

afterEach(() => {
  memoryStorage.clear();
  useRightPanelStore.setState({ byThreadKey: {} });
});

describe("closeThreadRightPanelTab (Cmd+W terminal PTY / confirmation guard)", () => {
  it("routes terminal tab closes through the registered terminal close handler instead of dropping the surface directly", () => {
    const threadId = "t-term-close";
    const ref = rightPanelThreadRef(threadId);
    useRightPanelStore.getState().openTerminal(ref, "term-1");

    const closeHandler = vi.fn();
    const unregister = registerThreadSurfaceCloser(ref, closeHandler);
    try {
      expect(closeThreadRightPanelTab(threadId)).toBe(true);
      expect(closeHandler).toHaveBeenCalledTimes(1);
      expect(closeHandler).toHaveBeenCalledWith(expect.objectContaining({ kind: "terminal", resourceId: "term-1" }));
      // Surface was NOT dropped directly behind the close handler's back (confirmation + host PTY close own it).
      const after = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref);
      expect(after.surfaces.some((s) => s.kind === "terminal" && s.resourceId === "term-1")).toBe(true);
    } finally {
      unregister();
    }
  });

  it("refuses to directly drop an active terminal tab when no closer is registered while still returning true", () => {
    const threadId = "t-term-unregistered";
    const ref = rightPanelThreadRef(threadId);
    useRightPanelStore.getState().openTerminal(ref, "term-2");

    expect(closeThreadRightPanelTab(threadId)).toBe(true);
    const after = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref);
    expect(after.surfaces.some((s) => s.kind === "terminal" && s.resourceId === "term-2")).toBe(true);
  });

  it("closes non-terminal tabs directly and defers side-chat tabs", () => {
    const threadId = "t-diff-side";
    const ref = rightPanelThreadRef(threadId);
    useRightPanelStore.getState().open(ref, "diff");
    expect(closeThreadRightPanelTab(threadId)).toBe(true);
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref).surfaces).toHaveLength(0);

    useRightPanelStore.getState().openSideChat(ref, { threadId: "side-1", title: "Side 1" });
    expect(closeThreadRightPanelTab(threadId)).toBe(false);
  });
});
