import { describe, expect, it } from "vitest";
import {
  applyPreset,
  closePane,
  collectPanes,
  collectSplits,
  computePaneRenderTiers,
  createMuxLayout,
  equalizeSplitPanes,
  findPane,
  focusPane,
  focusPaneBySlot,
  movePane,
  MUX_CLOSED_STACK_LIMIT,
  MUX_MIN_CHILD_WEIGHT,
  muxPaneSlots,
  normalizeWeightPair,
  reopenClosedPane,
  resolveCmdW,
  resolveLinkedTerminalThreadKey,
  setDockedTerminalOpen,
  setPaneContent,
  setTerminalBinding,
  splitPane,
  toggleMaximizePane,
  updateSplitWeights,
  type ChatPaneContent,
  type MuxLayoutState,
  type MuxNode,
  type MuxPaneContent,
  type TerminalPaneContent,
} from "./muxLayout.ts";
import { deserializeMuxLayout, MUX_LAYOUT_SCHEMA, parseMuxLayout, serializeMuxLayout } from "./muxLayoutCodec.ts";
import * as barrel from "./index.ts";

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

/** Compact picture of the tree for structural assertions. */
function shape(node: MuxNode): unknown {
  if (node.type === "pane") return node.id;
  return { [node.direction === "horizontal" ? "row" : "col"]: [shape(node.children[0]), shape(node.children[1])] };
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

describe("createMuxLayout", () => {
  it("starts with one focused chat pane", () => {
    const state = createMuxLayout();
    assertInvariants(state);
    expect(state.root).toEqual({ type: "pane", id: "mux-pane-1", content: chat(null) });
    expect(state.lastActiveChatPaneId).toBe("mux-pane-1");
  });

  it("is exported from the package barrel", () => {
    expect(barrel.createMuxLayout).toBe(createMuxLayout);
    expect(barrel.resolveCmdW).toBe(resolveCmdW);
    expect(barrel.deserializeMuxLayout).toBe(deserializeMuxLayout);
  });
});

describe("normalizeWeightPair", () => {
  it("normalizes to 100 and clamps each child to the minimum", () => {
    expect(normalizeWeightPair(1, 3)).toEqual([25, 75]);
    expect(normalizeWeightPair(5, 95)).toEqual([18, 82]);
    expect(normalizeWeightPair(99, 1)).toEqual([82, 18]);
    expect(normalizeWeightPair(1, 2)).toEqual([33.33, 66.67]);
  });

  it("rejects unusable input", () => {
    expect(normalizeWeightPair(0, 0)).toBeNull();
    expect(normalizeWeightPair(-1, 50)).toBeNull();
    expect(normalizeWeightPair(Number.NaN, 50)).toBeNull();
    expect(normalizeWeightPair(Number.POSITIVE_INFINITY, 50)).toBeNull();
  });
});

describe("splitPane", () => {
  it("places the new pane on each edge and focuses it", () => {
    const base = createMuxLayout(chat("a"));
    const cases = [
      ["right", { row: ["mux-pane-1", "mux-pane-2"] }],
      ["horizontal", { row: ["mux-pane-1", "mux-pane-2"] }],
      ["left", { row: ["mux-pane-2", "mux-pane-1"] }],
      ["bottom", { col: ["mux-pane-1", "mux-pane-2"] }],
      ["vertical", { col: ["mux-pane-1", "mux-pane-2"] }],
      ["top", { col: ["mux-pane-2", "mux-pane-1"] }],
    ] as const;
    for (const [placement, expected] of cases) {
      const result = split(base, "mux-pane-1", placement, launcher);
      expect(result.outcome).toBe("split");
      expect(shape(result.state.root)).toEqual(expected);
      expect(result.state.focusedPaneId).toBe("mux-pane-2");
      expect(result.state.focusStack).toEqual(["mux-pane-2", "mux-pane-1"]);
    }
  });

  it("splits a nested pane in place with 50/50 weights", () => {
    const { state, a, b, c } = threePanes();
    expect(shape(state.root)).toEqual({ row: [a, { col: [b, c] }] });
    for (const node of collectSplits(state.root)) expect(node.weights).toEqual([50, 50]);
  });

  it("focuses an already open chat thread instead of opening it twice", () => {
    const { state, a } = threePanes();
    const result = splitPane(state, state.focusedPaneId, "right", chat("thread-a"));
    expect(result.outcome).toBe("focused_existing");
    expect(result.paneId).toBe(a);
    expect(collectPanes(result.state.root)).toHaveLength(3);
    expect(result.state.focusedPaneId).toBe(a);
    assertInvariants(result.state);
  });

  it("allows several empty chats and terminals (only thread keys dedupe)", () => {
    let state = createMuxLayout(chat(null));
    state = split(state, state.focusedPaneId, "right", chat(null)).state;
    state = split(state, state.focusedPaneId, "right", terminal(["t1"])).state;
    state = split(state, state.focusedPaneId, "right", terminal(["t1"])).state;
    expect(collectPanes(state.root)).toHaveLength(4);
  });

  it("enforces the default cap of 6 panes and a custom cap", () => {
    let state = createMuxLayout(launcher);
    for (let index = 0; index < 5; index += 1) state = split(state, state.focusedPaneId, "right", launcher).state;
    expect(collectPanes(state.root)).toHaveLength(6);
    const capped = splitPane(state, state.focusedPaneId, "bottom", launcher);
    expect(capped).toEqual({ state, outcome: "max_panes", paneId: null });
    const custom = splitPane(createMuxLayout(), "mux-pane-1", "right", launcher, { maxPanes: 1 });
    expect(custom.outcome).toBe("max_panes");
    const overCap = splitPane(state, state.focusedPaneId, "bottom", launcher, { maxPanes: 7 });
    expect(overCap.outcome).toBe("max_panes");
  });

  it("still dedupes at the cap", () => {
    let state = createMuxLayout(chat("keep"));
    for (let index = 0; index < 5; index += 1) state = split(state, state.focusedPaneId, "right", launcher).state;
    expect(splitPane(state, state.focusedPaneId, "right", chat("keep")).outcome).toBe("focused_existing");
  });

  it("reports a missing target and leaves the layout alone", () => {
    const state = createMuxLayout();
    expect(splitPane(state, "nope", "right", launcher)).toEqual({ state, outcome: "missing_pane", paneId: null });
  });

  it("clears a maximized pane so the new pane is visible", () => {
    const { state, c } = threePanes();
    const maximized = toggleMaximizePane(state, c);
    const result = split(maximized, c, "right", launcher);
    expect(result.state.maximizedPaneId).toBeNull();
  });
});

describe("movePane", () => {
  it("re-splits the target on each edge and keeps the source id", () => {
    const { state, a, b, c } = threePanes();
    const left = movePane(state, a, c, "left");
    assertInvariants(left.state);
    expect(left.outcome).toBe("moved");
    expect(shape(left.state.root)).toEqual({ col: [b, { row: [a, c] }] });
    expect(left.state.focusedPaneId).toBe(a);
    expect(findPane(left.state.root, a)?.content).toEqual(chat("thread-a"));
    expect(shape(movePane(state, a, c, "right").state.root)).toEqual({ col: [b, { row: [c, a] }] });
    expect(shape(movePane(state, a, c, "top").state.root)).toEqual({ col: [b, { col: [a, c] }] });
    expect(shape(movePane(state, a, c, "bottom").state.root)).toEqual({ col: [b, { col: [c, a] }] });
    expect(shape(movePane(state, c, a, "left").state.root)).toEqual({ row: [{ row: [c, a] }, b] });
  });

  it("swaps on the center zone without changing ids or structure", () => {
    const { state, a, b, c } = threePanes();
    const result = movePane(state, a, c, "center");
    assertInvariants(result.state);
    expect(result.outcome).toBe("swapped");
    expect(shape(result.state.root)).toEqual({ row: [c, { col: [b, a] }] });
    expect(findPane(result.state.root, c)?.content).toEqual(terminal(["t1"]));
    expect(collectSplits(result.state.root).map((node) => node.id)).toEqual(collectSplits(state.root).map((node) => node.id));
  });

  it("ignores self drops and unknown panes", () => {
    const { state, a } = threePanes();
    expect(movePane(state, a, a, "left")).toEqual({ state, outcome: "noop", paneId: null });
    expect(movePane(state, "x", a, "left").outcome).toBe("missing_pane");
    expect(movePane(state, a, "x", "center").outcome).toBe("missing_pane");
  });
});

describe("resolveCmdW cascade", () => {
  it("step 1: closes the active PTY tab when the terminal pane has more than one", () => {
    const { state, c } = threePanes();
    const withTabs = setPaneContent(state, c, terminal(["t1", "t2", "t3"], "t2")).state;
    const first = resolveCmdW(withTabs);
    expect(first).toMatchObject({ action: "close_terminal_tab", paneId: c, terminalId: "t2", steps: [1] });
    expect(findPane(first.state.root, c)?.content).toEqual(terminal(["t1", "t3"], "t3"));
    const second = resolveCmdW(first.state);
    expect(second.terminalId).toBe("t3");
    expect(findPane(second.state.root, c)?.content).toEqual(terminal(["t1"], "t1"));
    const third = resolveCmdW(second.state);
    expect(third).toMatchObject({ action: "close_pane", paneId: c, steps: [3, 4, 5] });
    assertInvariants(third.state);
  });

  it("step 1: closes the last tab when no tab is marked active", () => {
    const { state, c } = threePanes();
    const withTabs = setPaneContent(state, c, terminal(["t1", "t2"], null)).state;
    const result = resolveCmdW(withTabs);
    expect(result.terminalId).toBe("t2");
    expect(findPane(result.state.root, c)?.content).toEqual(terminal(["t1"], "t1"));
  });

  it("step 2: closes the docked terminal drawer of the focused chat before the pane", () => {
    const { state, b } = threePanes();
    const opened = focusPane(setDockedTerminalOpen(state, b, true), b);
    const first = resolveCmdW(opened);
    expect(first).toMatchObject({ action: "close_docked_terminal", paneId: b, steps: [2] });
    expect(findPane(first.state.root, b)?.content).toEqual(chat("thread-b", false));
    expect(collectPanes(first.state.root)).toHaveLength(3);
    expect(resolveCmdW(first.state).action).toBe("close_pane");
  });

  it("steps 3-5: closes the pane, unwraps the split and restores MRU focus", () => {
    const { state, a, b, c } = threePanes();
    const ordered = focusPane(focusPane(focusPane(state, b), a), c);
    expect(ordered.focusStack).toEqual([c, a, b]);
    const result = resolveCmdW(ordered);
    assertInvariants(result.state);
    expect(shape(result.state.root)).toEqual({ row: [a, b] });
    expect(result.state.focusedPaneId).toBe(a);
    expect(result.state.focusStack).toEqual([a, b]);
    expect(result.state.closedStack.at(-1)).toMatchObject({ pane: { id: c }, anchorPaneId: b, zone: "bottom", weight: 50 });
  });

  it("step 3: a closed launcher is not pushed onto the closed stack", () => {
    const s0 = createMuxLayout(chat("a"));
    const s1 = split(s0, "mux-pane-1", "right", launcher).state;
    const result = resolveCmdW(s1);
    expect(result.action).toBe("close_pane");
    expect(result.state.closedStack).toEqual([]);
    expect(result.state.root).toEqual(s0.root);
  });

  it("step 6: never closes the last pane; content resets to a launcher, a launcher stays", () => {
    const s0 = createMuxLayout(chat("solo"));
    const reset = resolveCmdW(s0);
    assertInvariants(reset.state);
    expect(reset).toMatchObject({ action: "reset_last_pane", paneId: "mux-pane-1", steps: [6] });
    expect(collectPanes(reset.state.root).map((pane) => pane.content)).toEqual([launcher]);
    expect(reset.state.lastActiveChatPaneId).toBeNull();
    const protectedResult = resolveCmdW(reset.state);
    expect(protectedResult).toMatchObject({ action: "protected_last_pane", steps: [6] });
    expect(protectedResult.state).toBe(reset.state);
    const reopened = reopenClosedPane(reset.state);
    expect(reopened.outcome).toBe("reopened");
    expect(reopened.state.root).toEqual(s0.root);
    assertInvariants(reopened.state);
  });

  it("never empties the layout however often Cmd+W is pressed", () => {
    let state = threePanes().state;
    state = setPaneContent(state, state.focusedPaneId, terminal(["t1", "t2"])).state;
    for (let press = 0; press < 12; press += 1) {
      state = resolveCmdW(state).state;
      assertInvariants(state);
    }
    expect(collectPanes(state.root).map((pane) => pane.content.kind)).toEqual(["launcher"]);
  });
});

describe("closePane", () => {
  it("closing an unfocused pane keeps focus and the MRU order", () => {
    const { state, a, b, c } = threePanes();
    const result = closePane(state, a);
    assertInvariants(result.state);
    expect(result.steps).toEqual([3, 4]);
    expect(result.state.focusedPaneId).toBe(c);
    expect(shape(result.state.root)).toEqual({ col: [b, c] });
    expect(result.state.closedStack.at(-1)).toMatchObject({ anchorPaneId: b, zone: "left" });
  });

  it("clears maximize and moves the last active chat when those panes close", () => {
    const { state, a, b } = threePanes();
    const maximized = toggleMaximizePane(focusPane(state, b), b);
    const result = closePane(maximized, b);
    expect(result.state.maximizedPaneId).toBeNull();
    expect(result.state.lastActiveChatPaneId).toBe(a);
    assertInvariants(result.state);
  });

  it("is a noop for an unknown pane", () => {
    const state = createMuxLayout();
    expect(closePane(state, "nope")).toMatchObject({ state, action: "noop", steps: [] });
  });

  it("keeps the closed stack bounded", () => {
    let state = createMuxLayout(launcher);
    for (let index = 0; index < MUX_CLOSED_STACK_LIMIT + 5; index += 1) {
      state = split(state, state.focusedPaneId, "right", chat(`t-${index}`)).state;
      state = closePane(state, state.focusedPaneId).state;
    }
    expect(state.closedStack).toHaveLength(MUX_CLOSED_STACK_LIMIT);
    expect(state.closedStack.at(-1)?.pane.content).toEqual(chat(`t-${MUX_CLOSED_STACK_LIMIT + 4}`));
    assertInvariants(state);
  });
});

describe("reopenClosedPane", () => {
  it("puts the pane back next to its neighbour with its id and weight", () => {
    const { state, c } = threePanes();
    const resized = updateSplitWeights(state, (collectSplits(state.root)[1] as { id: string }).id, [70, 30]);
    const closed = closePane(resized, c).state;
    const result = reopenClosedPane(closed);
    assertInvariants(result.state);
    expect(result).toMatchObject({ outcome: "reopened", paneId: c });
    expect(shape(result.state.root)).toEqual(shape(state.root));
    expect(collectSplits(result.state.root)[1]?.weights).toEqual([70, 30]);
    expect(result.state.focusedPaneId).toBe(c);
    expect(result.state.closedStack).toEqual([]);
  });

  it("reopens in LIFO order", () => {
    const { state, b, c } = threePanes();
    const closed = closePane(closePane(state, c).state, b).state;
    const first = reopenClosedPane(closed);
    expect(first.paneId).toBe(b);
    expect(reopenClosedPane(first.state).paneId).toBe(c);
  });

  it("falls back to the focused pane when the old neighbour is gone", () => {
    const { state, a, b, c } = threePanes();
    const closed = closePane(closePane(state, c).state, b).state;
    const dropped = { ...closed, closedStack: closed.closedStack.slice(0, 1) };
    const result = reopenClosedPane(dropped);
    expect(shape(result.state.root)).toEqual({ col: [a, c] });
    assertInvariants(result.state);
  });

  it("focuses a chat thread that was opened again meanwhile", () => {
    const { state, b } = threePanes();
    const closed = closePane(state, b).state;
    const reopenedElsewhere = split(closed, closed.focusedPaneId, "right", chat("thread-b"));
    const result = reopenClosedPane(reopenedElsewhere.state);
    expect(result).toMatchObject({ outcome: "focused_existing", paneId: reopenedElsewhere.paneId });
    expect(result.state.closedStack).toEqual([]);
    assertInvariants(result.state);
  });

  it("respects the pane cap unless a launcher can be replaced", () => {
    let state = createMuxLayout(chat("x"));
    state = split(state, state.focusedPaneId, "right", chat("y")).state;
    const closed = closePane(state, state.focusedPaneId).state;
    const full = split(closed, closed.focusedPaneId, "right", terminal(["t"])).state;
    expect(reopenClosedPane(full, { maxPanes: 2 })).toEqual({ state: full, outcome: "max_panes", paneId: null });
    const withLauncher = setPaneContent(full, full.focusedPaneId, launcher).state;
    const replaced = reopenClosedPane(withLauncher, { maxPanes: 2 });
    expect(replaced.outcome).toBe("reopened");
    expect(collectPanes(replaced.state.root).map((pane) => pane.content)).toEqual([chat("x"), chat("y")]);
  });

  it("reports an empty stack", () => {
    const state = createMuxLayout();
    expect(reopenClosedPane(state)).toEqual({ state, outcome: "empty", paneId: null });
  });
});

describe("weights", () => {
  it("updateSplitWeights normalizes, clamps and ignores invalid input", () => {
    const { state } = threePanes();
    const rootId = (state.root as { id: string }).id;
    expect((updateSplitWeights(state, rootId, [2, 1]).root as { weights: unknown }).weights).toEqual([66.67, 33.33]);
    expect((updateSplitWeights(state, rootId, [1, 99]).root as { weights: unknown }).weights).toEqual([18, 82]);
    expect(updateSplitWeights(state, rootId, [50, 50])).toBe(state);
    expect(updateSplitWeights(state, rootId, [1, 2, 3])).toBe(state);
    expect(updateSplitWeights(state, rootId, [0, 0])).toBe(state);
    expect(updateSplitWeights(state, "nope", [1, 2])).toBe(state);
  });

  it("equalizeSplitPanes gives every pane an equal share along each direction", () => {
    let state = createMuxLayout(launcher);
    state = split(state, "mux-pane-1", "right", launcher).state;
    state = split(state, state.focusedPaneId, "right", launcher).state;
    state = split(state, "mux-pane-1", "bottom", launcher).state;
    const skewed = collectSplits(state.root).reduce((acc, node) => updateSplitWeights(acc, node.id, [80, 20]), state);
    const equal = equalizeSplitPanes(skewed);
    assertInvariants(equal);
    const [outer, left, right] = collectSplits(equal.root);
    expect(outer?.weights).toEqual([33.33, 66.67]);
    expect(left?.weights).toEqual([50, 50]);
    expect(right?.weights).toEqual([50, 50]);
    expect(equalizeSplitPanes(equal)).toBe(equal);
  });

  it("equalizeSplitPanes can target one subtree", () => {
    const { state } = threePanes();
    const [outer, inner] = collectSplits(state.root);
    const skewed = updateSplitWeights(updateSplitWeights(state, outer!.id, [70, 30]), inner!.id, [70, 30]);
    const result = equalizeSplitPanes(skewed, inner!.id);
    expect(collectSplits(result.root).map((node) => node.weights)).toEqual([[70, 30], [50, 50]]);
    expect(equalizeSplitPanes(skewed, "nope")).toBe(skewed);
  });
});

describe("focus", () => {
  it("focusPane maintains the MRU stack and the last active chat", () => {
    const { state, a, b, c } = threePanes();
    expect(state.focusStack).toEqual([c, b, a]);
    expect(state.lastActiveChatPaneId).toBe(b);
    const next = focusPane(state, a);
    expect(next.focusStack).toEqual([a, c, b]);
    expect(next.lastActiveChatPaneId).toBe(a);
    expect(focusPane(next, a)).toBe(next);
    expect(focusPane(next, "nope")).toBe(next);
    expect(focusPane(next, c).lastActiveChatPaneId).toBe(a);
  });

  it("focusPaneBySlot follows reading order and ignores bad slots", () => {
    const { state, a, b, c } = threePanes();
    expect(muxPaneSlots(state)).toEqual([a, b, c]);
    expect(focusPaneBySlot(state, 1).focusedPaneId).toBe(a);
    expect(focusPaneBySlot(state, 2).focusedPaneId).toBe(b);
    for (const slot of [0, 4, 7, 1.5]) expect(focusPaneBySlot(state, slot)).toBe(state);
  });

  it("focusing another pane leaves maximize", () => {
    const { state, a, c } = threePanes();
    const maximized = toggleMaximizePane(state, c);
    expect(maximized.maximizedPaneId).toBe(c);
    const next = focusPane(maximized, a);
    expect(next.maximizedPaneId).toBeNull();
    assertInvariants(next);
  });
});

describe("toggleMaximizePane", () => {
  it("maximizes and restores, focusing the pane", () => {
    const { state, a } = threePanes();
    const maximized = toggleMaximizePane(state, a);
    assertInvariants(maximized);
    expect(maximized).toMatchObject({ maximizedPaneId: a, focusedPaneId: a });
    expect(toggleMaximizePane(maximized).maximizedPaneId).toBeNull();
  });

  it("does nothing with a single pane or an unknown id", () => {
    const single = createMuxLayout();
    expect(toggleMaximizePane(single)).toBe(single);
    const { state } = threePanes();
    expect(toggleMaximizePane(state, "nope")).toBe(state);
  });
});

describe("pane content and terminal binding", () => {
  it("setTerminalBinding pins and relinks, rejecting invalid bindings and non-terminal panes", () => {
    const { state, a, c } = threePanes();
    const pinned = setTerminalBinding(state, c, { mode: "pinned", machineId: "m1", cwd: "/repo", threadKey: "thread-a" });
    expect((findPane(pinned.root, c)?.content as TerminalPaneContent).binding).toEqual({
      mode: "pinned",
      machineId: "m1",
      cwd: "/repo",
      threadKey: "thread-a",
    });
    expect((findPane(setTerminalBinding(pinned, c, { mode: "linked" }).root, c)?.content as TerminalPaneContent).binding).toEqual({ mode: "linked" });
    expect(setTerminalBinding(state, c, { mode: "pinned", machineId: "", cwd: "/repo" })).toBe(state);
    expect(setTerminalBinding(state, c, { mode: "pinned", machineId: "m1", cwd: " " })).toBe(state);
    expect(setTerminalBinding(state, a, { mode: "linked" })).toBe(state);
  });

  it("a linked terminal follows the last active chat pane", () => {
    const { state, a } = threePanes();
    expect(resolveLinkedTerminalThreadKey(state)).toBe("thread-b");
    expect(resolveLinkedTerminalThreadKey(focusPane(state, a))).toBe("thread-a");
    expect(resolveLinkedTerminalThreadKey(createMuxLayout(launcher))).toBeNull();
  });

  it("setPaneContent dedupes chat threads and updates the last active chat", () => {
    const { state, a, b } = threePanes();
    expect(setPaneContent(state, a, chat("thread-b"))).toMatchObject({ outcome: "focused_existing", paneId: b });
    const same = setPaneContent(state, b, chat("thread-b", true));
    expect(same.outcome).toBe("updated");
    const toTerminal = setPaneContent(state, b, terminal(["t9"]));
    expect(toTerminal.state.lastActiveChatPaneId).toBe(a);
    assertInvariants(toTerminal.state);
    expect(setPaneContent(state, "nope", launcher).outcome).toBe("missing_pane");
  });

  it("setDockedTerminalOpen only touches chat panes", () => {
    const { state, c } = threePanes();
    expect(setDockedTerminalOpen(state, c, true)).toBe(state);
    expect(setDockedTerminalOpen(state, "mux-pane-1", false)).toBe(state);
  });
});

describe("applyPreset", () => {
  it("builds each preset shape and fills empty slots with launchers", () => {
    const base = createMuxLayout(chat("a"));
    const pair = applyPreset(base, "pair");
    assertInvariants(pair);
    expect(shape(pair.root)).toEqual({ row: ["mux-pane-1", "mux-pane-2"] });
    expect(findPane(pair.root, "mux-pane-2")?.content).toEqual(launcher);
    const three = applyPreset(base, "onePlusTwo");
    expect(shape(three.root)).toEqual({ row: ["mux-pane-1", { col: ["mux-pane-2", "mux-pane-3"] }] });
    const quad = applyPreset(base, "quad");
    assertInvariants(quad);
    expect(shape(quad.root)).toEqual({ col: [{ row: ["mux-pane-1", "mux-pane-2"] }, { row: ["mux-pane-3", "mux-pane-4"] }] });
    expect(quad.focusedPaneId).toBe("mux-pane-1");
  });

  it("keeps panes in reading order, keeps the focused pane, and stacks the overflow", () => {
    const { state, a, b, c } = threePanes();
    const single = applyPreset(state, "single");
    assertInvariants(single);
    expect(single.root).toBe(findPane(state.root, c));
    expect(single.closedStack.map((entry) => entry.pane.id)).toEqual([a, b]);
    const pair = applyPreset(focusPane(state, a), "pair");
    expect(shape(pair.root)).toEqual({ row: [a, b] });
    expect(reopenClosedPane(pair).paneId).toBe(c);
  });
});

describe("computePaneRenderTiers", () => {
  it("streams the focused pane live and refreshes other visible panes at 1 fps", () => {
    const { state, a, b, c } = threePanes();
    expect(computePaneRenderTiers(state, false)).toEqual(new Map([[a, "visible_1fps"], [b, "visible_1fps"], [c, "live_60fps"]]));
  });

  it("pauses everything but the focused pane in narrow mode", () => {
    const { state, a, b, c } = threePanes();
    expect(computePaneRenderTiers(focusPane(state, a), true)).toEqual(new Map([[a, "live_60fps"], [b, "paused_0fps"], [c, "paused_0fps"]]));
  });

  it("pauses panes hidden behind a maximized pane", () => {
    const { state, a, b, c } = threePanes();
    const maximized = toggleMaximizePane(state, b);
    for (const narrow of [false, true]) {
      expect(computePaneRenderTiers(maximized, narrow)).toEqual(new Map([[a, "paused_0fps"], [b, "live_60fps"], [c, "paused_0fps"]]));
    }
  });

  it("covers a single pane", () => {
    expect(computePaneRenderTiers(createMuxLayout(), true)).toEqual(new Map([["mux-pane-1", "live_60fps"]]));
  });
});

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
