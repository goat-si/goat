// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { UiStore } from "./uiState.ts";

describe("native agent navigation state", () => {
  it("clears the agent when leaving its parent and allows history to restore both", () => {
    const store = new UiStore({ mode: "threads", threadId: "parent" }, null);
    const nativeAgent = { parentThreadId: "parent", key: "native" };
    store.set({ nativeAgent });
    store.set({ threadId: "other" });
    expect(store.get().nativeAgent).toBeNull();
    store.set({ threadId: "parent", nativeAgent });
    expect(store.get().nativeAgent).toEqual(nativeAgent);
    store.set({ mode: "bots" });
    expect(store.get().nativeAgent).toBeNull();
  });
});

describe("routine draft from a bot", () => {
  it("keeps the bot's new-routine draft only while Routines is open", () => {
    const store = new UiStore({ mode: "bots", botId: "reviewer" }, null);
    store.set({ mode: "routines", routineDraftBotId: "reviewer", returnTo: { botId: "reviewer" } });
    expect(store.get().routineDraftBotId).toBe("reviewer");
    store.set({ mode: "bots", botId: "reviewer" });
    expect(store.get().routineDraftBotId).toBeNull();
    // Opening Routines from the rail later starts without a bot.
    store.set({ mode: "routines" });
    expect(store.get().routineDraftBotId).toBeNull();
  });
});

describe("UiStore persistence debounce and legacy readPositions cap (P1-1)", () => {
  beforeEach(() => {
    localStorage.clear();
  });
  afterEach(() => {
    vi.useRealTimers();
    localStorage.clear();
  });

  it("debounces rapid UiStore.set writes by 300ms and flushes synchronously on pagehide", () => {
    vi.useFakeTimers();
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    setItem.mockClear();

    const store = new UiStore({ mode: "threads", threadId: "t0" }, "goat2.ui.debounce.test");
    for (let i = 1; i <= 10; i++) {
      store.set({ threadId: `t${i}` });
    }
    expect(setItem).toHaveBeenCalledTimes(0);

    vi.advanceTimersByTime(299);
    expect(setItem).toHaveBeenCalledTimes(0);

    vi.advanceTimersByTime(1);
    expect(setItem).toHaveBeenCalledTimes(1);
    expect(JSON.parse(localStorage.getItem("goat2.ui.debounce.test") ?? "{}").threadId).toBe("t10");

    // Subsequent update flushes immediately on pagehide without waiting 300ms.
    store.set({ threadId: "t11" });
    expect(setItem).toHaveBeenCalledTimes(1);
    window.dispatchEvent(new Event("pagehide"));
    expect(setItem).toHaveBeenCalledTimes(2);
    expect(JSON.parse(localStorage.getItem("goat2.ui.debounce.test") ?? "{}").threadId).toBe("t11");

    // Reloading a new UiStore on the same key flushes any pending write first.
    store.set({ threadId: "t12" });
    expect(setItem).toHaveBeenCalledTimes(2);
    const reloaded = new UiStore({}, "goat2.ui.debounce.test");
    expect(setItem).toHaveBeenCalledTimes(3);
    expect(reloaded.get().threadId).toBe("t12");

    setItem.mockRestore();
  });

  it("caps bloated legacy hostReadState=true readPositions to 100 entries on load", () => {
    const bloated: Record<string, { seq: number; excerpt: string }> = {};
    for (let i = 0; i < 300; i++) bloated[`t-${i}`] = { seq: i, excerpt: "" };
    localStorage.setItem(
      "goat2.ui.bloated.test",
      JSON.stringify({ hostReadState: true, readPositions: bloated }),
    );
    const store = new UiStore({}, "goat2.ui.bloated.test");
    const keys = Object.keys(store.get().readPositions ?? {});
    expect(keys).toHaveLength(100);
    expect(keys[0]).toBe("t-200");
    expect(keys[99]).toBe("t-299");
  });
});
