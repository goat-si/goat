// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { bindUiHistory } from "./history.ts";
import { UiStore } from "./uiState.ts";

describe("split thread history", () => {
  it("restores the selected split on back and forward", () => {
    window.history.replaceState(null, "");
    const store = new UiStore({ splitThreadId: null, panelOpen: false }, null);
    const unbind = bindUiHistory(store);
    const before = window.history.state;
    store.set({ splitThreadId: "first", panelOpen: true });
    const first = window.history.state;
    store.set({ splitThreadId: "second" });
    const second = window.history.state;
    window.dispatchEvent(new PopStateEvent("popstate", { state: first }));
    expect(store.get().splitThreadId).toBe("first");
    window.dispatchEvent(new PopStateEvent("popstate", { state: before }));
    expect(store.get().splitThreadId).toBeNull();
    expect(store.get().panelOpen).toBe(false);
    window.dispatchEvent(new PopStateEvent("popstate", { state: second }));
    expect(store.get().splitThreadId).toBe("second");
    expect(store.get().panelOpen).toBe(true);
    unbind();
  });
});
