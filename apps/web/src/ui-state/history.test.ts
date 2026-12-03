// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { bindUiHistory, canGoBackInUiHistory } from "./history.ts";
import { UiStore } from "./uiState.ts";

describe("split thread history", () => {
  it("restores the selected split on back and forward and tracks in-app back depth", () => {
    window.history.replaceState(null, "");
    const store = new UiStore({ splitThreadId: null, panelOpen: false }, null);
    const unbind = bindUiHistory(store);
    expect(canGoBackInUiHistory()).toBe(false);
    const before = window.history.state;
    store.set({ splitThreadId: "first", panelOpen: true });
    expect(canGoBackInUiHistory()).toBe(true);
    const first = window.history.state;
    store.set({ splitThreadId: "second" });
    const second = window.history.state;
    window.dispatchEvent(new PopStateEvent("popstate", { state: first }));
    expect(store.get().splitThreadId).toBe("first");
    expect(canGoBackInUiHistory()).toBe(true);
    window.dispatchEvent(new PopStateEvent("popstate", { state: before }));
    expect(store.get().splitThreadId).toBeNull();
    expect(store.get().panelOpen).toBe(false);
    expect(canGoBackInUiHistory()).toBe(false);
    window.dispatchEvent(new PopStateEvent("popstate", { state: second }));
    expect(store.get().splitThreadId).toBe("second");
    expect(store.get().panelOpen).toBe(true);
    expect(canGoBackInUiHistory()).toBe(true);
    unbind();
  });
});
