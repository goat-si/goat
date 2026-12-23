import { describe, expect, it } from "vitest";
import {
  activeTab,
  canOpenTerminal,
  closeTab,
  equalizeTab,
  EMPTY_TERMINALS_WORKSPACE,
  locateTerminal,
  movePaneFocusIn,
  newLauncherTab,
  openTerminal,
  paneOf,
  panesOf,
  parseTerminalsWorkspace,
  pruneWorkspace,
  removePane,
  renameTab,
  replaceTerminal,
  resizeSplit,
  serializeTerminalsWorkspace,
  shownTerminals,
  splitWith,
  TERMINALS_MAX_PANES,
  TERMINALS_MAX_TABS,
  toggleZoom,
  type TerminalRef,
  type TerminalsWorkspaceState,
} from "./terminalsWorkspace.ts";

const ref = (terminalId: string, threadKey = "t-1", machineId = "local"): TerminalRef => ({ threadKey, terminalId, machineId, cwd: "/repo/" + terminalId });

function withTerminal(state: TerminalsWorkspaceState, r: TerminalRef) {
  return openTerminal(state, r).state;
}

describe("terminals workspace layout", () => {
  it("opens a terminal in a new tab, and a second open of the same PTY focuses its pane instead of duplicating it", () => {
    const first = openTerminal(EMPTY_TERMINALS_WORKSPACE, ref("a"));
    expect(first.outcome).toBe("new_tab");
    expect(first.state.tabs).toHaveLength(1);
    expect(first.state.owners).toEqual(["t-1"]);
    const second = openTerminal(first.state, ref("b"));
    expect(second.outcome).toBe("new_tab");
    const again = openTerminal(second.state, ref("a"));
    expect(again.outcome).toBe("focused");
    expect(again.state.tabs).toHaveLength(2);
    expect(again.state.activeTabId).toBe(first.state.tabs[0]!.id);
  });

  it("fills a focused launcher before it opens another tab", () => {
    const launcher = newLauncherTab(EMPTY_TERMINALS_WORKSPACE);
    const opened = openTerminal(launcher, ref("a"));
    expect(opened.outcome).toBe("replaced_launcher");
    expect(opened.state.tabs).toHaveLength(1);
    expect(shownTerminals(opened.state).map((e) => e.ref.terminalId)).toEqual(["a"]);
  });

  it("splits right and down, focuses the new pane, and refuses past the pane cap", () => {
    let state = withTerminal(EMPTY_TERMINALS_WORKSPACE, ref("a"));
    const tab = activeTab(state)!;
    const right = splitWith(state, tab.id, tab.layout.focusedPaneId, "right", ref("b"));
    expect(right.ok).toBe(true);
    state = right.state;
    const afterRight = activeTab(state)!;
    expect(afterRight.layout.root.type === "split" && afterRight.layout.root.direction).toBe("horizontal");
    expect(paneOf(afterRight.layout, afterRight.layout.focusedPaneId)?.content).toMatchObject({ activeTerminalId: "b" });
    const down = splitWith(state, afterRight.id, afterRight.layout.focusedPaneId, "down", ref("c"));
    expect(down.ok).toBe(true);
    state = down.state;
    for (let i = 3; i < TERMINALS_MAX_PANES; i++) {
      const t = activeTab(state)!;
      state = splitWith(state, t.id, t.layout.focusedPaneId, "right", ref("x" + i)).state;
    }
    const full = activeTab(state)!;
    expect(panesOf(full.layout.root)).toHaveLength(TERMINALS_MAX_PANES);
    expect(splitWith(state, full.id, full.layout.focusedPaneId, "right", ref("over")).ok).toBe(false);
  });

  it("zooms the focused pane and restores the split", () => {
    let state = withTerminal(EMPTY_TERMINALS_WORKSPACE, ref("a"));
    const tab = activeTab(state)!;
    state = splitWith(state, tab.id, tab.layout.focusedPaneId, "right", ref("b")).state;
    const zoomed = toggleZoom(state, tab.id);
    expect(activeTab(zoomed)!.layout.maximizedPaneId).toBe(activeTab(state)!.layout.focusedPaneId);
    expect(activeTab(toggleZoom(zoomed, tab.id))!.layout.maximizedPaneId).toBeNull();
    // A single pane has nothing to zoom over.
    const single = withTerminal(EMPTY_TERMINALS_WORKSPACE, ref("solo"));
    expect(toggleZoom(single, activeTab(single)!.id)).toBe(single);
  });

  it("closing a pane unwraps its split and moves focus; the last pane of a tab closes the tab unless it is the only one", () => {
    let state = withTerminal(EMPTY_TERMINALS_WORKSPACE, ref("a"));
    const tab = activeTab(state)!;
    state = splitWith(state, tab.id, tab.layout.focusedPaneId, "right", ref("b")).state;
    const bPane = locateTerminal(state, ref("b"))!;
    state = removePane(state, tab.id, bPane.paneId);
    const after = activeTab(state)!;
    expect(after.layout.root.type).toBe("pane");
    expect(paneOf(after.layout, after.layout.focusedPaneId)?.content).toMatchObject({ activeTerminalId: "a" });
    // Only tab: its last pane becomes a launcher.
    const aPane = locateTerminal(state, ref("a"))!;
    const emptied = removePane(state, tab.id, aPane.paneId);
    expect(emptied.tabs).toHaveLength(1);
    expect(activeTab(emptied)!.layout.root).toMatchObject({ type: "pane", content: { kind: "launcher" } });
    // Two tabs: the emptied tab closes and the other activates.
    const two = withTerminal(withTerminal(EMPTY_TERMINALS_WORKSPACE, ref("a")), ref("b"));
    const bAt = locateTerminal(two, ref("b"))!;
    const closed = removePane(two, bAt.tabId, bAt.paneId);
    expect(closed.tabs).toHaveLength(1);
    expect(closed.activeTabId).toBe(two.tabs[0]!.id);
  });

  it("closes a tab and activates its neighbour; caps the number of tabs", () => {
    let state = EMPTY_TERMINALS_WORKSPACE;
    for (let i = 0; i < TERMINALS_MAX_TABS; i++) state = newLauncherTab(state);
    expect(newLauncherTab(state)).toBe(state);
    // The focused launcher of the last tab still takes one; after that there is nowhere to put a new terminal.
    expect(canOpenTerminal(state)).toBe(true);
    const full = withTerminal(state, ref("a"));
    expect(canOpenTerminal(full)).toBe(false);
    const capped = openTerminal(full, ref("b", "t-other"));
    expect(capped.outcome).toBe("tab_cap");
    expect(capped.state.owners).toContain("t-other");
    const middle = state.tabs[3]!.id;
    const closed = closeTab({ ...state, activeTabId: middle }, middle);
    expect(closed.activeTabId).toBe(state.tabs[4]!.id);
  });

  it("a restart's new PTY takes the old pane; renames trim and reset", () => {
    let state = withTerminal(EMPTY_TERMINALS_WORKSPACE, ref("a"));
    state = replaceTerminal(state, ref("a"), ref("a2"));
    expect(shownTerminals(state).map((e) => e.ref.terminalId)).toEqual(["a2"]);
    const tabId = state.tabs[0]!.id;
    expect(renameTab(state, tabId, "  build  ").tabs[0]!.title).toBe("build");
    expect(renameTab(renameTab(state, tabId, "x"), tabId, "   ").tabs[0]!.title).toBeNull();
  });

  it("prunes panes of terminals the host no longer lists, keeps unknown ones, and drops owners with nothing left", () => {
    let state = withTerminal(EMPTY_TERMINALS_WORKSPACE, ref("a", "t-1"));
    state = withTerminal(state, ref("b", "t-2"));
    state = { ...state, owners: [...state.owners, "t-3"] };
    const pruned = pruneWorkspace(
      state,
      (r) => (r.terminalId === "b" ? false : null),
      (key) => (key === "t-3" ? false : null),
    );
    expect(shownTerminals(pruned).map((e) => e.ref.terminalId)).toEqual(["a"]);
    expect(pruned.tabs).toHaveLength(1);
    expect(pruned.owners).toEqual(["t-1", "t-2"]);
  });

  it("round-trips through storage and drops invalid tabs without throwing", () => {
    let state = withTerminal(EMPTY_TERMINALS_WORKSPACE, ref("a"));
    const tab = activeTab(state)!;
    state = splitWith(state, tab.id, tab.layout.focusedPaneId, "down", ref("b")).state;
    state = renameTab(state, tab.id, "server");
    const parsed = parseTerminalsWorkspace(serializeTerminalsWorkspace(state));
    expect(shownTerminals(parsed)).toEqual(shownTerminals(state));
    expect(parsed.tabs[0]!.title).toBe("server");
    expect(parsed.activeTabId).toBe(state.activeTabId);
    expect(parseTerminalsWorkspace("{nope")).toBe(EMPTY_TERMINALS_WORKSPACE);
    const broken = JSON.parse(serializeTerminalsWorkspace(state));
    broken.tabs.push({ id: "tab-9", title: 3, layout: { root: { type: "split" } } });
    const repaired = parseTerminalsWorkspace(JSON.stringify(broken));
    expect(repaired.tabs).toHaveLength(1);
    expect(repaired.nextTabId).toBeGreaterThan(1);
  });
});

describe("terminals pane chords", () => {
  const two = () => {
    const opened = withTerminal(EMPTY_TERMINALS_WORKSPACE, ref("a"));
    const tab = activeTab(opened)!;
    return splitWith(opened, tab.id, tab.layout.focusedPaneId, "right", ref("b")).state;
  };
  const idOf = (state: TerminalsWorkspaceState, terminalId: string) => locateTerminal(state, ref(terminalId))!.paneId;
  const order = (state: TerminalsWorkspaceState) => panesOf(activeTab(state)!.layout.root).map((pane) => pane.id);

  it("focuses the neighbour, stops at the edge, and swaps while the moved pane keeps the focus", () => {
    const state = two();
    const tabId = activeTab(state)!.id;
    const [a, b] = [idOf(state, "a"), idOf(state, "b")];
    const left = movePaneFocusIn(state, tabId, b, "focus", "left");
    expect(activeTab(left)!.layout.focusedPaneId).toBe(a);
    expect(movePaneFocusIn(left, tabId, a, "focus", "left")).toBe(left);
    const swapped = movePaneFocusIn(left, tabId, a, "swap", "right");
    expect(order(swapped)).toEqual([b, a]);
    expect(activeTab(swapped)!.layout.focusedPaneId).toBe(a);
    expect(order(movePaneFocusIn(swapped, tabId, a, "swap", "left"))).toEqual([a, b]);
  });

  it("evens a resized split", () => {
    const state = two();
    const tab = activeTab(state)!;
    const resized = resizeSplit(state, tab.id, tab.layout.root.id, [70, 30]);
    const root = activeTab(equalizeTab(resized, tab.id))!.layout.root;
    expect(root.type === "split" ? root.weights : null).toEqual([50, 50]);
  });
});
