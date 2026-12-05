import { describe, expect, it } from "vitest";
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
