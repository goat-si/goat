// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { BOT_TAB_COLORS, BOT_TAB_COLORS_KEPT, botTabColorStore, parseBotTabColors, setBotTabColor } from "./botChatTabColors.ts";

const KEY = "goat2.botChatTabColors.v1";
const fromOtherWindow = (value: string | null) => {
  if (value === null) localStorage.removeItem(KEY);
  else localStorage.setItem(KEY, value);
  window.dispatchEvent(new StorageEvent("storage", { key: KEY, newValue: value }));
};
beforeEach(() => fromOtherWindow(null));
afterEach(() => fromOtherWindow(null));

describe("bot chat tab colours", () => {
  it("offers eight colours", () => {
    expect(BOT_TAB_COLORS).toEqual(["red", "orange", "yellow", "green", "teal", "blue", "purple", "pink"]);
  });

  it("keeps a chosen colour in storage and removes it with None", () => {
    setBotTabColor("t1", "green");
    expect(botTabColorStore.get()).toEqual({ t1: "green" });
    expect(JSON.parse(localStorage.getItem(KEY) ?? "null")).toEqual({ t1: "green" });
    setBotTabColor("t1", null);
    expect(botTabColorStore.get()).toEqual({});
  });

  it("drops what is no colour and survives broken storage", () => {
    expect(parseBotTabColors({ a: "blue", b: "url(evil)", c: 4 })).toEqual({ a: "blue" });
    expect(parseBotTabColors(["blue"])).toEqual({});
    fromOtherWindow("{broken");
    expect(botTabColorStore.get()).toEqual({});
  });

  it("does not undo a colour another window chose meanwhile", () => {
    setBotTabColor("mine", "red");
    // Written by another window; its storage event has not arrived yet.
    localStorage.setItem(KEY, JSON.stringify({ mine: "red", theirs: "blue" }));
    setBotTabColor("mine", "teal");
    expect(botTabColorStore.get()).toEqual({ mine: "teal", theirs: "blue" });
  });

  it("forgets the oldest choice past its limit", () => {
    fromOtherWindow(JSON.stringify(Object.fromEntries(Array.from({ length: BOT_TAB_COLORS_KEPT }, (_, i) => ["t" + i, "red"]))));
    setBotTabColor("newest", "pink");
    const kept = botTabColorStore.get();
    expect(Object.keys(kept)).toHaveLength(BOT_TAB_COLORS_KEPT);
    expect(kept["t0"]).toBeUndefined();
    expect(kept["newest"]).toBe("pink");
  });
});
