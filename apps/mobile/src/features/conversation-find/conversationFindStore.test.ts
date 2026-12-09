import { afterEach, describe, expect, it } from "vite-plus/test";

import {
  closeConversationFind,
  openConversationFind,
  readConversationFind,
  setConversationFindQuery,
  subscribeConversationFind,
} from "./conversationFindStore";

afterEach(() => closeConversationFind());

describe("conversation find store", () => {
  it("is open in one conversation at a time and keeps the query when reopened there", () => {
    openConversationFind("env:t1");
    setConversationFindQuery("env:t1", "find");
    const first = readConversationFind().openId;
    openConversationFind("env:t1");
    expect(readConversationFind()).toMatchObject({ key: "env:t1", query: "find" });
    // Reopening asks the bar to take focus and select its text again.
    expect(readConversationFind().openId).toBe(first + 1);
    openConversationFind("bot:main");
    expect(readConversationFind()).toMatchObject({ key: "bot:main", query: "" });
  });

  it("opens with a carried query, ignores another conversation's typing and closes only its own", () => {
    openConversationFind("env:t1", "from history");
    expect(readConversationFind().query).toBe("from history");
    setConversationFindQuery("env:t2", "stale");
    expect(readConversationFind().query).toBe("from history");
    closeConversationFind("env:t2");
    expect(readConversationFind().key).toBe("env:t1");
    closeConversationFind("env:t1");
    expect(readConversationFind()).toMatchObject({ key: null, query: "" });
  });

  it("notifies on change only", () => {
    let calls = 0;
    const stop = subscribeConversationFind(() => calls++);
    openConversationFind("env:t1");
    setConversationFindQuery("env:t1", "a");
    setConversationFindQuery("env:t1", "a");
    closeConversationFind("other");
    stop();
    expect(calls).toBe(2);
  });
});

describe("a history hit's start", () => {
  it("is kept on open and dropped when the person types", () => {
    openConversationFind("env:t1", "find", "m7");
    expect(readConversationFind().start).toBe("m7");
    setConversationFindQuery("env:t1", "find");
    expect(readConversationFind().start).toBe("m7");
    setConversationFindQuery("env:t1", "finds");
    expect(readConversationFind().start).toBeNull();
    openConversationFind("env:t1");
    expect(readConversationFind().start).toBeNull();
  });
});
