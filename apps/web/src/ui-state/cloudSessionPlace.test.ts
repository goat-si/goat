// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { bindUiHistory } from "./history.ts";
import { buildReturnContext, buildReturnPatch, isNewChatOpen, panelKeyOf, UiStore } from "./uiState.ts";

const ref = { id: "s-1", machine: null };
const there = { id: "s-1", machine: { nodeId: "n1", name: "Mac" } };
let stop = () => {};
afterEach(() => stop());

describe("an open cloud session as a place of the thread screen", () => {
  it("is open instead of a thread or a job, and naming either leaves it", () => {
    const store = new UiStore({ mode: "threads", threadId: "t1" }, null);
    store.set({ threadId: null, cloudSessionRef: ref });
    expect(store.get()).toMatchObject({ threadId: null, externalJobId: null, cloudSessionRef: ref });
    store.set({ threadId: null, externalJobId: "j1" });
    expect(store.get()).toMatchObject({ externalJobId: "j1", cloudSessionRef: null });
    store.set({ threadId: null, cloudSessionRef: there });
    store.set({ threadId: "t2" });
    expect(store.get()).toMatchObject({ threadId: "t2", cloudSessionRef: null });
  });

  it("has a panel of its own on each machine, and is not New chat", () => {
    const keys = [ref, there].map((cloudSessionRef) => panelKeyOf({ threadId: null, cloudSessionRef }));
    expect(new Set([...keys, panelKeyOf({ threadId: "s-1" })]).size).toBe(3);
    expect(isNewChatOpen({ mode: "threads", threadId: null })).toBe(true);
    expect(isNewChatOpen({ mode: "threads", threadId: null, cloudSessionRef: ref })).toBe(false);
    expect(isNewChatOpen({ mode: "threads", threadId: null, externalJobId: "j1" })).toBe(false);
  });

  it("comes back after Settings", () => {
    const store = new UiStore({ mode: "threads", threadId: null, cloudSessionRef: there }, null);
    store.set(buildReturnPatch(buildReturnContext(store.get())));
    expect(store.get().cloudSessionRef).toEqual(there);
  });

  it("is a step of its own in the history", () => {
    const store = new UiStore({ mode: "threads", threadId: "t1" }, null);
    stop = bindUiHistory(store);
    store.set({ threadId: null, cloudSessionRef: ref });
    const place = window.history.state as unknown;
    store.set({ threadId: "t2" });
    window.dispatchEvent(new PopStateEvent("popstate", { state: place }));
    expect(store.get()).toMatchObject({ threadId: null, cloudSessionRef: ref });
  });
});
