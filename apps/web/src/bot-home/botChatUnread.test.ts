// W3-Chat S2g RM-11: which bot answers count as new while the person reads older messages.
import { describe, expect, it } from "vitest";
import { initialUnread, unreadReducer } from "./botChatUnread.ts";

describe("unreadReducer", () => {
  it("counts answers that arrive while scrolled up and marks where they start", () => {
    let s = initialUnread("t", ["a"]);
    s = unreadReducer(s, { type: "scroll", atBottom: false });
    s = unreadReducer(s, { type: "answers", keys: ["a", "b"] });
    s = unreadReducer(s, { type: "answers", keys: ["a", "b", "c"] });
    expect(s.unread).toEqual(["b", "c"]);
    expect(s.dividerKey).toBe("b");
  });

  it("does not count answers that arrive while the person is at the bottom", () => {
    let s = initialUnread("t", ["a"]);
    s = unreadReducer(s, { type: "answers", keys: ["a", "b"] });
    expect(s.unread).toEqual([]);
    expect(s.dividerKey).toBeNull();
  });

  it("does not count older history loaded above while scrolled up", () => {
    let s = initialUnread("t", ["c"]);
    s = unreadReducer(s, { type: "scroll", atBottom: false });
    s = unreadReducer(s, { type: "answers", keys: ["a", "b", "c"] });
    expect(s.unread).toEqual([]);
    s = unreadReducer(s, { type: "answers", keys: ["a", "b", "c", "d"] });
    expect(s.unread).toEqual(["d"]);
  });

  it("jump and reaching the bottom reset the count and keep the divider; dismiss and send clear both", () => {
    let s = unreadReducer(initialUnread("t", []), { type: "scroll", atBottom: false });
    s = unreadReducer(s, { type: "answers", keys: ["a"] });
    const jumped = unreadReducer(s, { type: "jumped" });
    expect(jumped.unread).toEqual([]);
    expect(jumped.dividerKey).toBe("a");
    const bottom = unreadReducer(s, { type: "scroll", atBottom: true });
    expect(bottom.unread).toEqual([]);
    expect(bottom.dividerKey).toBe("a");
    expect(unreadReducer(s, { type: "dismissed" })).toMatchObject({ unread: [], dividerKey: null });
    expect(unreadReducer(s, { type: "sent" })).toMatchObject({ unread: [], dividerKey: null });
  });

  it("starts a new divider for the next batch after the count was reset", () => {
    let s = unreadReducer(initialUnread("t", []), { type: "scroll", atBottom: false });
    s = unreadReducer(s, { type: "answers", keys: ["a"] });
    s = unreadReducer(s, { type: "jumped" });
    s = unreadReducer(s, { type: "answers", keys: ["a", "b"] });
    expect(s).toMatchObject({ unread: ["b"], dividerKey: "b" });
  });

  it("does not count the replay before the log caught up or a history page that shares no answer with what was known", () => {
    let s = unreadReducer(initialUnread("t", []), { type: "scroll", atBottom: false });
    s = unreadReducer(s, { type: "answers", keys: ["a", "b"], baseline: true });
    expect(s.unread).toEqual([]);
    expect(s.dividerKey).toBeNull();
    s = unreadReducer(s, { type: "answers", keys: ["x", "y"] });
    expect(s.unread).toEqual([]);
    s = unreadReducer(s, { type: "answers", keys: ["x", "y", "c"] });
    expect(s.unread).toEqual(["c"]);
  });

  it("returns the same state when nothing changed", () => {
    const s = initialUnread("t", ["a"]);
    expect(unreadReducer(s, { type: "answers", keys: ["a"] })).toBe(s);
    expect(unreadReducer(s, { type: "scroll", atBottom: true })).toBe(s);
  });

  it("starts over for another thread with its answers already read", () => {
    let s = unreadReducer(initialUnread("t", ["a"]), { type: "scroll", atBottom: false });
    s = unreadReducer(s, { type: "answers", keys: ["a", "b"] });
    expect(unreadReducer(s, { type: "reset", threadId: "u", keys: ["x"] })).toEqual(initialUnread("u", ["x"]));
  });
});
