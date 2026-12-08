// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { bindUiHistory, canGoBackInUiHistory, replaceNextThreadRedirect } from "./history.ts";
import { UiStore } from "./uiState.ts";

describe("thread redirect history", () => {
  it("an open thread found to run elsewhere replaces its entry, so Back skips the place that redirects", () => {
    window.history.replaceState(null, "");
    const store = new UiStore({ mode: "threads", threadId: "list" }, null);
    const unbind = bindUiHistory(store);
    store.set({ threadId: ":remote:[\"peer-a\",\"t-child\"]" });
    expect(canGoBackInUiHistory()).toBe(true);
    const pendingIndex = (window.history.state as { goat2HistoryIndex: number }).goat2HistoryIndex;
    replaceNextThreadRedirect();
    store.set({ threadId: ":remote:[\"peer-b\",\"t-child\"]" });
    const redirected = window.history.state as { goat2Place: { threadId: string }; goat2HistoryIndex: number };
    expect(redirected.goat2Place.threadId).toBe(":remote:[\"peer-b\",\"t-child\"]");
    expect(redirected.goat2HistoryIndex).toBe(pendingIndex);
    // The next ordinary move adds an entry again.
    store.set({ threadId: "t-other" });
    expect((window.history.state as { goat2HistoryIndex: number }).goat2HistoryIndex).toBe(pendingIndex + 1);
    unbind();
  });
});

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
