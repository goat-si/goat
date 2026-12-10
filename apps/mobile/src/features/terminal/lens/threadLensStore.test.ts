import { afterEach, describe, expect, it } from "vite-plus/test";

import {
  clearThreadLens,
  EMPTY_THREAD_LENS,
  readThreadLens,
  reconcileThreadLens,
  resetThreadLensStoreForTests,
  showLensChat,
  showLensTerminal,
  terminalsRemovedSince,
} from "./threadLensStore";

const key = "env-1:thread-1";
const running = (terminalId: string, lastActiveAt = 0) => ({ terminalId, status: "running" as const, lastActiveAt });

afterEach(() => resetThreadLensStoreForTests());

describe("thread lens store", () => {
  it("showing chat keeps every terminal view mounted", () => {
    showLensTerminal(key, "t1", ["t1"], 1);
    showLensTerminal(key, "t2", ["t1", "t2"], 2);
    showLensChat(key);
    expect(readThreadLens(key)).toMatchObject({ lens: "chat", activeTerminalId: "t2", mounted: ["t1", "t2"] });
  });

  it("returning to the terminal side shows the last active terminal without remounting", () => {
    showLensTerminal(key, "t1", ["t1"], 1);
    showLensChat(key);
    showLensTerminal(key, "t1", ["t1"], 5);
    expect(readThreadLens(key)).toMatchObject({ lens: "terminal", mounted: ["t1"], lastActive: { t1: 5 } });
  });

  it("a just-opened terminal the host has not listed yet survives a list update", () => {
    showLensTerminal(key, "t9", ["t9"], 1);
    reconcileThreadLens(key, [running("t1")], []);
    expect(readThreadLens(key)).toMatchObject({ lens: "terminal", activeTerminalId: "t9", mounted: ["t9"] });
  });

  it("switching to another terminal keeps a just-opened, not yet listed view mounted", () => {
    showLensTerminal(key, "t9", ["t1"], 1);
    showLensTerminal(key, "t1", ["t1"], 2);
    expect(readThreadLens(key).mounted).toEqual(["t9", "t1"]);
  });

  it("a terminal closed elsewhere unmounts; the active one falls back to the most recent other, or to chat", () => {
    showLensTerminal(key, "t1", ["t1", "t2"], 1);
    showLensTerminal(key, "t2", ["t1", "t2"], 2);
    reconcileThreadLens(key, [running("t1", 1)], ["t2"]);
    expect(readThreadLens(key)).toMatchObject({ lens: "terminal", activeTerminalId: "t1", mounted: ["t1"] });
    reconcileThreadLens(key, [], ["t1"]);
    expect(readThreadLens(key)).toMatchObject({ lens: "chat", activeTerminalId: null, mounted: [] });
  });

  it("leaving the thread clears its entry", () => {
    showLensTerminal(key, "t1", ["t1"], 1);
    clearThreadLens(key);
    expect(readThreadLens(key)).toBe(EMPTY_THREAD_LENS);
  });
});

describe("host list baseline per thread", () => {
  it("reports terminals that left the same thread's list", () => {
    const first = terminalsRemovedSince(null, "env:a", ["t1", "t2"]);
    expect(first.removed).toEqual([]);
    expect(terminalsRemovedSince(first.baseline, "env:a", ["t2"]).removed).toEqual(["t1"]);
  });

  it("starts a new baseline when the screen moves to another thread", () => {
    const first = terminalsRemovedSince(null, "env:a", ["t1", "t2"]);
    const moved = terminalsRemovedSince(first.baseline, "env:b", []);
    expect(moved.removed).toEqual([]);
    expect(moved.baseline).toEqual({ key: "env:b", ids: [] });
  });
});
