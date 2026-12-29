import { describe, expect, it } from "vitest";
import {
  closePane,
  collectPanes,
  collectSplits,
  createMuxLayout,
  findPane,
  MUX_CLOSED_STACK_LIMIT,
  MUX_MIN_CHILD_WEIGHT,
  setDockedTerminalOpen,
  setTerminalBinding,
  splitPane,
  toggleMaximizePane,
  updateSplitWeights,
  type ChatPaneContent,
  type MuxLayoutState,
  type MuxPaneContent,
  type TerminalPaneContent,
} from "./muxLayout.ts";
import { deserializeMuxLayout, MUX_LAYOUT_SCHEMA, parseMuxLayout, serializeMuxLayout } from "./muxLayoutCodec.ts";

const chat = (threadKey: string | null, dockedTerminalOpen = false): ChatPaneContent => ({ kind: "chat", threadKey, dockedTerminalOpen });
const terminal = (terminalIds: readonly string[], activeTerminalId: string | null = terminalIds[0] ?? null): TerminalPaneContent => ({
  kind: "terminal",
  binding: { mode: "linked" },
  activeTerminalId,
  terminalIds,
});
const launcher: MuxPaneContent = { kind: "launcher" };

/** Every layout the engine returns must satisfy these. */
function assertInvariants(state: MuxLayoutState, maxPanes = 6): void {
  const panes = collectPanes(state.root);
  expect(panes.length).toBeGreaterThanOrEqual(1);
  expect(panes.length).toBeLessThanOrEqual(maxPanes);
  const ids = [...panes.map((pane) => pane.id), ...collectSplits(state.root).map((split) => split.id)];
  expect(new Set(ids).size).toBe(ids.length);
  for (const split of collectSplits(state.root)) {
    expect(split.children).toHaveLength(2);
    expect(Math.abs(split.weights[0] + split.weights[1] - 100)).toBeLessThan(1e-9);
    expect(Math.min(...split.weights)).toBeGreaterThanOrEqual(MUX_MIN_CHILD_WEIGHT);
  }
  expect(findPane(state.root, state.focusedPaneId)).not.toBeNull();
  expect(state.focusStack[0]).toBe(state.focusedPaneId);
  expect(new Set(state.focusStack).size).toBe(state.focusStack.length);
  for (const id of state.focusStack) expect(findPane(state.root, id)).not.toBeNull();
  if (state.maximizedPaneId !== null) {
    expect(state.maximizedPaneId).toBe(state.focusedPaneId);
    expect(panes.length).toBeGreaterThan(1);
  }
  if (state.lastActiveChatPaneId !== null) expect(findPane(state.root, state.lastActiveChatPaneId)?.content.kind).toBe("chat");
  const threadKeys = panes.flatMap((pane) => (pane.content.kind === "chat" && pane.content.threadKey !== null ? [pane.content.threadKey] : []));
  expect(new Set(threadKeys).size).toBe(threadKeys.length);
  expect(state.closedStack.length).toBeLessThanOrEqual(MUX_CLOSED_STACK_LIMIT);
  for (const entry of state.closedStack) expect(entry.pane.content.kind).not.toBe("launcher");
}

function split(state: MuxLayoutState, target: string, placement: Parameters<typeof splitPane>[2], content: MuxPaneContent) {
  const result = splitPane(state, target, placement, content);
  assertInvariants(result.state);
  return result;
}

/** Three panes: A | (B / C) built through the public API. */
function threePanes() {
  const s0 = createMuxLayout(chat("thread-a"));
  const b = split(s0, "mux-pane-1", "right", chat("thread-b"));
  const c = split(b.state, b.paneId as string, "bottom", terminal(["t1"]));
  return { state: c.state, a: "mux-pane-1", b: b.paneId as string, c: c.paneId as string };
}

describe("serialization", () => {
  function richLayout(): MuxLayoutState {
    let { state, a, c } = threePanes();
    state = setTerminalBinding(state, c, { mode: "pinned", machineId: "m1", cwd: "/repo" });
    state = setDockedTerminalOpen(state, a, true);
    state = split(state, a, "top", launcher).state;
    state = closePane(state, a).state;
    state = toggleMaximizePane(state, c);
    return updateSplitWeights(state, (state.root as { id: string }).id, [61.5, 38.5]);
  }

  it("round-trips a layout exactly and keeps generating fresh ids", () => {
    const state = richLayout();
    const restored = deserializeMuxLayout(serializeMuxLayout(state));
    expect(restored).toEqual(state);
    assertInvariants(restored);
    const next = split(restored, restored.focusedPaneId, "right", launcher);
    expect(next.paneId).toBe(`mux-pane-${state.nextId}`);
  });

  it("falls back to a clean layout for corrupted or foreign input", () => {
    const clean = createMuxLayout();
    const bad = [
      null,
      undefined,
      "",
      "{not json",
      "[]",
      "null",
      JSON.stringify({ schema: "other", version: 1, layout: {} }),
      JSON.stringify({ schema: MUX_LAYOUT_SCHEMA, version: 2, layout: createMuxLayout() }),
      JSON.stringify({ schema: MUX_LAYOUT_SCHEMA, version: 1, layout: { root: { type: "pane", id: "p", content: { kind: "video" } } } }),
      "x".repeat(300 * 1024),
    ];
    for (const raw of bad) expect(deserializeMuxLayout(raw)).toEqual(clean);
    const custom = createMuxLayout(launcher);
    expect(deserializeMuxLayout("{", { fallback: () => custom })).toBe(custom);
  });

  it("rejects structurally invalid trees", () => {
    const pane = (id: string) => ({ type: "pane", id, content: { kind: "launcher" } });
    const splitOf = (id: string, children: unknown[], weights: unknown[] = [50, 50]) => ({ type: "split", id, direction: "horizontal", children, weights });
    const invalidRoots = [
      splitOf("s", [pane("a")]),
      splitOf("s", [pane("a"), pane("a")]),
      splitOf("a", [pane("a"), pane("b")]),
      splitOf("s", [pane("a"), pane("b")], [0, 0]),
      splitOf("s", [pane("a"), pane("b")], ["50", 50]),
      { ...splitOf("s", [pane("a"), pane("b")]), direction: "diagonal" },
      { type: "pane", id: "", content: { kind: "launcher" } },
      { type: "pane", id: "a", content: { kind: "chat", threadKey: 5, dockedTerminalOpen: false } },
      { type: "pane", id: "a", content: { kind: "terminal", binding: { mode: "pinned", machineId: "m" }, activeTerminalId: null, terminalIds: [] } },
      { type: "pane", id: "a", content: { kind: "terminal", binding: { mode: "linked" }, activeTerminalId: null, terminalIds: ["t", "t"] } },
    ];
    for (const root of invalidRoots) expect(parseMuxLayout({ root })).toBeNull();
    let deep: unknown = pane("leaf");
    for (let depth = 0; depth < 20; depth += 1) deep = splitOf(`s${depth}`, [deep, pane(`p${depth}`)]);
    expect(parseMuxLayout({ root: deep })).toBeNull();
    let seven: unknown = pane("p0");
    for (let index = 1; index < 7; index += 1) seven = splitOf(`s${index}`, [seven, pane(`p${index}`)]);
    expect(parseMuxLayout({ root: seven })).toBeNull();
    expect(parseMuxLayout({ root: seven }, { maxPanes: 7 })).toBeNull();
  });

  it("restores each chat thread in one pane only", () => {
    const root = {
      type: "split",
      id: "s",
      direction: "horizontal",
      children: [
        { type: "pane", id: "a", content: { kind: "chat", threadKey: "x", dockedTerminalOpen: false } },
        { type: "pane", id: "b", content: { kind: "chat", threadKey: "x", dockedTerminalOpen: true } },
      ],
      weights: [50, 50],
    };
    const state = deserializeMuxLayout(JSON.stringify({ schema: MUX_LAYOUT_SCHEMA, version: 1, layout: { root } }));
    assertInvariants(state);
    expect(collectPanes(state.root).map((pane) => [pane.id, pane.content])).toEqual([
      ["a", chat("x")],
      ["b", chat(null, true)],
    ]);
  });

  it("rejects id counters that could overflow into duplicate ids", () => {
    const pane = { type: "pane", id: "mux-pane-1", content: { kind: "launcher" } };
    expect(parseMuxLayout({ root: pane, nextId: Number.MAX_SAFE_INTEGER })).toBeNull();
    expect(parseMuxLayout({ root: { ...pane, id: "mux-pane-9007199254740990" } })).toBeNull();
    expect(parseMuxLayout({ root: pane, nextId: 5 })?.nextId).toBe(5);
  });

  it("validates restored pinned bindings like setTerminalBinding does", () => {
    const content = (binding: unknown) => ({ kind: "terminal", binding, activeTerminalId: null, terminalIds: [] });
    const pane = (binding: unknown) => ({ type: "pane", id: "p", content: content(binding) });
    expect(parseMuxLayout({ root: pane({ mode: "pinned", machineId: " ", cwd: "/repo" }) })).toBeNull();
    expect(parseMuxLayout({ root: pane({ mode: "pinned", machineId: "m1", cwd: " " }) })).toBeNull();
    expect(parseMuxLayout({ root: pane({ mode: "pinned", machineId: "m1", cwd: "/repo" }) })).not.toBeNull();
  });

  it("repairs bookkeeping around a valid tree", () => {
    const root = {
      type: "split",
      id: "mux-split-9",
      direction: "vertical",
      children: [
        { type: "pane", id: "mux-pane-3", content: { kind: "terminal", binding: { mode: "linked" }, activeTerminalId: "gone", terminalIds: ["t1", "t2"] } },
        { type: "pane", id: "mux-pane-4", content: { kind: "chat", threadKey: null, dockedTerminalOpen: false } },
      ],
      weights: [10, 30],
    };
    const parsed = parseMuxLayout({
      root,
      focusedPaneId: "ghost",
      focusStack: ["mux-pane-4", "ghost", "mux-pane-4", 7],
      closedStack: [
        { pane: { type: "pane", id: "mux-pane-12", content: { kind: "chat", threadKey: "z", dockedTerminalOpen: false } }, anchorPaneId: "mux-pane-3", zone: "nowhere", weight: 400 },
        { pane: { type: "pane", id: "mux-pane-3", content: { kind: "chat", threadKey: "dup", dockedTerminalOpen: false } } },
        { pane: { type: "pane", id: "mux-pane-20", content: { kind: "launcher" } } },
        "junk",
      ],
      maximizedPaneId: "mux-pane-3",
      lastActiveChatPaneId: "mux-pane-3",
      nextId: "x",
    });
    expect(parsed).not.toBeNull();
    const state = parsed as MuxLayoutState;
    assertInvariants(state);
    expect((state.root as { weights: unknown }).weights).toEqual([25, 75]);
    expect((findPane(state.root, "mux-pane-3")?.content as TerminalPaneContent).activeTerminalId).toBe("t1");
    expect(state.focusedPaneId).toBe("mux-pane-4");
    expect(state.focusStack).toEqual(["mux-pane-4"]);
    expect(state.closedStack).toEqual([{ pane: { type: "pane", id: "mux-pane-12", content: chat("z") }, anchorPaneId: "mux-pane-3", zone: "right", weight: 50 }]);
    expect(state.maximizedPaneId).toBeNull();
    expect(state.lastActiveChatPaneId).toBeNull();
    expect(state.nextId).toBe(13);
  });
});
