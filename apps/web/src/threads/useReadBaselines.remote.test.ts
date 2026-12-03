// @vitest-environment jsdom
import { createElement, useCallback, useState } from "react";
import { createRoot } from "react-dom/client";
import { act } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { UiState } from "../ui-state/uiState.ts";
import { threadKey } from "../host/threadIdentity.ts";

const machine = { nodeId: "air", name: "MacBook Air" };
const card = (id: string, excerpt: string, remote = false) => ({ id, kind: "user", appliedSeq: 3, latestAnswerExcerpt: excerpt, ...(remote ? { machine } : {}) });
const both = { t1: card("t1", "local answer"), [threadKey("t1", machine)]: card("t1", "remote answer", true) };
const feed: { cards: Record<string, unknown> } = { cards: both };
vi.mock("../host/HostProvider.tsx", () => ({
  useHostSelector: (pick: (s: unknown) => unknown) => pick({ state: { cards: feed.cards, cardsCaughtUp: true, machinesReplaying: [] }, fromCache: false }),
}));
const { useReadBaselines } = await import("./useReadBaselines.ts");
const { isThreadUnread } = await import("./readState.ts");

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
let root: ReturnType<typeof createRoot> | null = null;
afterEach(() => { act(() => root?.unmount()); root = null; });

describe("useReadBaselines with a remote card (store key, never the bare id)", () => {
  it("settles when only a remote card is linked (the white-screen loop)", () => {
    feed.cards = { [threadKey("r9", machine)]: card("r9", "remote only", true) };
    let calls = 0;
    let latest: UiState = { hostReadState: false } as UiState;
    function Probe() {
      const [ui, setState] = useState<UiState>({ hostReadState: false } as UiState);
      latest = ui;
      const setUi = useCallback((patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => {
        calls += 1;
        if (calls > 50) throw new Error("useReadBaselines did not settle");
        setState((s) => ({ ...s, ...(typeof patch === "function" ? patch(s) : patch) }));
      }, []);
      useReadBaselines(ui, setUi as never);
      return null;
    }
    const el = document.createElement("div");
    act(() => { root = createRoot(el); root.render(createElement(Probe)); });
    expect(calls).toBeLessThanOrEqual(3);
    expect(Object.keys(latest.firstSeenAnswers ?? {})).toEqual([threadKey("r9", machine)]);
    feed.cards = both;
  });

  it("settles and gives a local and a remote card with the same id separate baselines", () => {
    let calls = 0;
    let latest: UiState = { hostReadState: false } as UiState;
    function Probe() {
      const [ui, setState] = useState<UiState>({ hostReadState: false } as UiState);
      latest = ui;
      const setUi = useCallback((patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => {
        calls += 1;
        if (calls > 50) throw new Error("useReadBaselines did not settle");
        setState((s) => ({ ...s, ...(typeof patch === "function" ? patch(s) : patch) }));
      }, []);
      useReadBaselines(ui, setUi as never);
      return null;
    }
    const el = document.createElement("div");
    act(() => { root = createRoot(el); root.render(createElement(Probe)); });
    expect(calls).toBeLessThanOrEqual(3);
    const seen = latest.firstSeenAnswers ?? {};
    expect(Object.keys(seen).sort()).toEqual(["t1", threadKey("t1", machine)].sort());
    expect(seen.t1).not.toEqual(seen[threadKey("t1", machine)]);
    const marks = { positions: {}, firstSeen: seen, hostReadState: false };
    expect(isThreadUnread(card("t1", "local answer"), null, marks)).toBe(false);
    expect(isThreadUnread(card("t1", "remote answer", true), null, marks)).toBe(false);
    expect(isThreadUnread(card("t1", "new remote answer", true), null, marks)).toBe(true);
    expect(isThreadUnread(card("t1", "remote answer", true), threadKey("t1", machine), marks)).toBe(false);
  });
  it("keeps an offline machine's read state and prunes a bare leftover id", () => {
    feed.cards = { t1: card("t1", "local answer") };
    const remoteKey = threadKey("r9", machine);
    let latest: UiState = {} as UiState;
    function Probe() {
      const [ui, setState] = useState<UiState>({ hostReadState: false, readBaselineDone: true, firstSeenAnswers: { t1: "x", [remoteKey]: "y", r9: "stale" }, readPositions: { [remoteKey]: { seq: 3, excerpt: "y" } } } as unknown as UiState);
      latest = ui;
      const setUi = useCallback((patch: Partial<UiState> | ((s: UiState) => Partial<UiState>)) => {
        setState((s) => ({ ...s, ...(typeof patch === "function" ? patch(s) : patch) }));
      }, []);
      useReadBaselines(ui, setUi as never);
      return null;
    }
    const el = document.createElement("div");
    act(() => { root = createRoot(el); root.render(createElement(Probe)); });
    expect(Object.keys(latest.firstSeenAnswers ?? {}).sort()).toEqual([remoteKey, "t1"].sort());
    expect(Object.keys(latest.readPositions ?? {})).toEqual([remoteKey]);
    feed.cards = both;
  });
});
