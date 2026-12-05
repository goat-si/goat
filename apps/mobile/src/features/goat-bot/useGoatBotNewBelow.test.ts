import { describe, expect, it } from "vite-plus/test";

import {
  goatBotNewBelowReducer as reduce,
  goatBotNewBelowIds,
  initialGoatBotNewBelow,
  type GoatBotNewBelow,
} from "./useGoatBotNewBelow";

const scrolledUp = (ids: ReadonlyArray<string>): GoatBotNewBelow =>
  reduce(initialGoatBotNewBelow("chat", ids), { type: "scroll", atEnd: false });

describe("goatBotNewBelowReducer", () => {
  it("counts a page the bot made (html.render) like its messages, never the person's own", () => {
    const rows = [
      { kind: "user", id: "mine" },
      { kind: "bot", id: "words" },
      { kind: "html-render", id: "page" },
      { kind: "day", id: "day" },
    ];
    expect(goatBotNewBelowIds(rows)).toEqual(["words", "page"]);
  });

  it("counts each bubble of a multi-bubble reply that arrives while the person reads further up", () => {
    let state = scrolledUp(["a"]);
    state = reduce(state, { type: "messages", ids: ["a", "b"] });
    state = reduce(state, { type: "messages", ids: ["a", "b", "c"] });
    state = reduce(state, { type: "messages", ids: ["a", "b", "c", "d"] });
    expect(state.unread).toEqual(["b", "c", "d"]);
  });

  it("counts a streaming reply once, however often its text grows", () => {
    let state = scrolledUp(["a"]);
    const grown = reduce(state, { type: "messages", ids: ["a", "b"] });
    state = grown;
    for (let delta = 0; delta < 5; delta += 1) state = reduce(state, { type: "messages", ids: ["a", "b"] });
    expect(state).toBe(grown);
    expect(state.unread).toEqual(["b"]);
  });

  it("reads what arrives while the chat shows its end", () => {
    const state = reduce(initialGoatBotNewBelow("chat", ["a"]), { type: "messages", ids: ["a", "b"] });
    expect(state.unread).toEqual([]);
    // Scrolling up later does not make it new.
    expect(reduce(state, { type: "scroll", atEnd: false }).unread).toEqual([]);
  });

  it("never counts older history loaded above", () => {
    let state = scrolledUp(["c"]);
    state = reduce(state, { type: "messages", ids: ["a", "b", "c"] });
    expect(state.unread).toEqual([]);
    state = reduce(state, { type: "messages", ids: ["x", "y"] });
    expect(state.unread).toEqual([]);
    state = reduce(state, { type: "messages", ids: ["a", "b", "c", "d"] });
    expect(state.unread).toEqual(["d"]);
  });

  it("clears the count when the person reaches the end, jumps there or sends", () => {
    const state = reduce(scrolledUp(["a"]), { type: "messages", ids: ["a", "b"] });
    expect(reduce(state, { type: "scroll", atEnd: true })).toMatchObject({ atEnd: true, unread: [] });
    const caughtUp = reduce(state, { type: "caught-up" });
    expect(caughtUp.unread).toEqual([]);
    // Still reading further up, the next message counts again.
    expect(reduce(caughtUp, { type: "messages", ids: ["a", "b", "c"] }).unread).toEqual(["c"]);
  });

  it("returns the same state when nothing changed", () => {
    const state = initialGoatBotNewBelow("chat", ["a"]);
    expect(reduce(state, { type: "messages", ids: ["a"] })).toBe(state);
    expect(reduce(state, { type: "scroll", atEnd: true })).toBe(state);
    expect(reduce(state, { type: "caught-up" })).toBe(state);
  });
});
