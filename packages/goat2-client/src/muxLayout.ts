// Multiplexer layout engine (Part 7 P1-26, MUX-1): pure reducers over the binary split tree of Chat and Terminal panes
// in View Chat (Antigravity multiConvoLayout UX adapted for GOAT). Every function takes a state and returns a new one
// (the same reference when nothing changes). Platform-neutral: no DOM, React, Electron or React Native.
import {
  chatPaneForThread,
  collectPanes,
  collectSplits,
  findPane,
  firstPane,
  isValidTerminalBinding,
  mapTree,
  MUX_CLOSED_STACK_LIMIT,
  MUX_DEFAULT_MAX_PANES,
  normalizeWeightPair,
  removePaneFromTree,
  replacePane,
  spanAlong,
  splitAtPane,
  swapPanes,
  type MuxClosedPane,
  type MuxDropZone,
  type MuxEdgeZone,
  type MuxLayoutState,
  type MuxNode,
  type MuxPaneContent,
  type MuxPaneNode,
  type MuxSplitNode,
  type MuxSplitPlacement,
  type MuxTerminalBinding,
} from "./muxLayoutTree.ts";

export {
  collectPanes,
  collectSplits,
  findPane,
  MUX_CLOSED_STACK_LIMIT,
  MUX_DEFAULT_MAX_PANES,
  MUX_MIN_CHILD_WEIGHT,
  normalizeWeightPair,
  type ChatPaneContent,
  type LauncherPaneContent,
  type MuxClosedPane,
  type MuxDropZone,
  type MuxEdgeZone,
  type MuxLayoutState,
  type MuxNode,
  type MuxPaneContent,
  type MuxPaneNode,
  type MuxSplitDirection,
  type MuxSplitNode,
  type MuxSplitPlacement,
  type MuxTerminalBinding,
  type TerminalPaneContent,
} from "./muxLayoutTree.ts";

export type MuxPreset = "single" | "pair" | "onePlusTwo" | "quad";
export type MuxRenderTier = "live_60fps" | "visible_1fps" | "paused_0fps";

export interface MuxLayoutOptions {
  /** Pane cap for operations that add panes; defaults to MUX_DEFAULT_MAX_PANES. */
  readonly maxPanes?: number;
}

export type MuxOpOutcome =
  | "split"
  | "updated"
  | "moved"
  | "swapped"
  | "reopened"
  | "focused_existing"
  | "max_panes"
  | "missing_pane"
  | "empty"
  | "noop";

export interface MuxOpResult {
  readonly state: MuxLayoutState;
  readonly outcome: MuxOpOutcome;
  /** The pane the operation created, moved, reopened or focused; null when it did nothing. */
  readonly paneId: string | null;
}

export type MuxCloseAction =
  | "close_terminal_tab"
  | "close_docked_terminal"
  | "close_pane"
  | "reset_last_pane"
  | "protected_last_pane"
  | "noop";

export interface MuxCloseResult {
  readonly state: MuxLayoutState;
  readonly action: MuxCloseAction;
  readonly paneId: string | null;
  readonly terminalId: string | null;
  /** Cascade steps applied, in order (see resolveCmdW). */
  readonly steps: readonly number[];
}

export const MUX_PRESET_PANE_COUNT: Readonly<Record<MuxPreset, number>> = {
  single: 1,
  pair: 2,
  onePlusTwo: 3,
  quad: 4,
};

export const MUX_DEFAULT_PANE_CONTENT: MuxPaneContent = { kind: "chat", threadKey: null, dockedTerminalOpen: false };
const LAUNCHER: MuxPaneContent = { kind: "launcher" };

export function createMuxLayout(content: MuxPaneContent = MUX_DEFAULT_PANE_CONTENT): MuxLayoutState {
  const pane: MuxPaneNode = { type: "pane", id: "mux-pane-1", content };
  return {
    root: pane,
    focusedPaneId: pane.id,
    focusStack: [pane.id],
    closedStack: [],
    maximizedPaneId: null,
    lastActiveChatPaneId: content.kind === "chat" ? pane.id : null,
    nextId: 2,
  };
}

function maxPanesOf(options: MuxLayoutOptions | undefined): number {
  const value = options?.maxPanes;
  return value !== undefined && Number.isInteger(value) && value >= 1 ? value : MUX_DEFAULT_MAX_PANES;
}

function allocateId(state: MuxLayoutState, prefix: "pane" | "split"): readonly [string, MuxLayoutState] {
  return [`mux-${prefix}-${state.nextId}`, { ...state, nextId: state.nextId + 1 }];
}

function result(state: MuxLayoutState, outcome: MuxOpOutcome, paneId: string | null): MuxOpResult {
  return { state, outcome, paneId };
}

function pushClosed(stack: readonly MuxClosedPane[], entry: MuxClosedPane): readonly MuxClosedPane[] {
  // A launcher holds nothing worth reopening, so Cmd+Shift+T skips straight to real content.
  if (entry.pane.content.kind === "launcher") return stack;
  return [...stack, entry].slice(-MUX_CLOSED_STACK_LIMIT);
}

/** Re-derives focus bookkeeping after the tree changed: drops ids of panes that are gone and keeps invariants. */
function reconcile(state: MuxLayoutState, preferredFocus?: string): MuxLayoutState {
  const present = (id: string | null): id is string => id !== null && findPane(state.root, id) !== null;
  const focusStack = state.focusStack.filter((id, index, all) => present(id) && all.indexOf(id) === index);
  const focusedPaneId =
    preferredFocus !== undefined && present(preferredFocus)
      ? preferredFocus
      : present(state.focusedPaneId)
        ? state.focusedPaneId
        : (focusStack[0] ?? firstPane(state.root).id);
  const isChat = (id: string) => findPane(state.root, id)?.content.kind === "chat";
  const lastActiveChatPaneId =
    state.lastActiveChatPaneId !== null && present(state.lastActiveChatPaneId) && isChat(state.lastActiveChatPaneId)
      ? state.lastActiveChatPaneId
      : (focusStack.find(isChat) ?? collectPanes(state.root).find((pane) => pane.content.kind === "chat")?.id ?? null);
  const paneCount = collectPanes(state.root).length;
  const maximizedPaneId = present(state.maximizedPaneId) && paneCount > 1 ? state.maximizedPaneId : null;
  return focusOn({ ...state, focusStack, focusedPaneId, lastActiveChatPaneId, maximizedPaneId }, focusedPaneId);
}

function focusOn(state: MuxLayoutState, paneId: string): MuxLayoutState {
  const pane = findPane(state.root, paneId);
  if (!pane) return state;
  const maximizedPaneId = state.maximizedPaneId !== null && state.maximizedPaneId !== paneId ? null : state.maximizedPaneId;
  const lastActiveChatPaneId = pane.content.kind === "chat" ? paneId : state.lastActiveChatPaneId;
  if (
    state.focusedPaneId === paneId &&
    state.focusStack[0] === paneId &&
    state.maximizedPaneId === maximizedPaneId &&
    state.lastActiveChatPaneId === lastActiveChatPaneId
  ) {
    return state;
  }
  return {
    ...state,
    focusedPaneId: paneId,
    focusStack: [paneId, ...state.focusStack.filter((id) => id !== paneId)],
    maximizedPaneId,
    lastActiveChatPaneId,
  };
}

/** Focuses a pane and moves it to the front of the MRU stack; focusing a pane hidden by a maximized one restores it. */
export function focusPane(state: MuxLayoutState, paneId: string): MuxLayoutState {
  return focusOn(state, paneId);
}

/** Panes in reading order (depth first, left/top child first); slot n is index n - 1. */
export function muxPaneSlots(state: MuxLayoutState): readonly string[] {
  return collectPanes(state.root).map((pane) => pane.id);
}

/** Cmd+1..Cmd+6: focuses the pane in that reading-order slot; out-of-range slots change nothing. */
export function focusPaneBySlot(state: MuxLayoutState, slot: number): MuxLayoutState {
  if (!Number.isInteger(slot) || slot < 1 || slot > MUX_DEFAULT_MAX_PANES) return state;
  const paneId = muxPaneSlots(state)[slot - 1];
  return paneId === undefined ? state : focusOn(state, paneId);
}

function placementZone(placement: MuxSplitPlacement): MuxEdgeZone {
  if (placement === "horizontal") return "right";
  if (placement === "vertical") return "bottom";
  return placement;
}

/**
 * Splits the target pane and puts a new pane with `content` on the given side ("horizontal" = right, "vertical" =
 * below), then focuses it. A chat thread that is already open is focused where it is instead of opening twice; a
 * layout at the pane cap stays unchanged.
 */
export function splitPane(
  state: MuxLayoutState,
  targetPaneId: string,
  placement: MuxSplitPlacement,
  content: MuxPaneContent,
  options?: MuxLayoutOptions,
): MuxOpResult {
  if (!findPane(state.root, targetPaneId)) return result(state, "missing_pane", null);
  if (content.kind === "chat" && content.threadKey !== null) {
    const existing = chatPaneForThread(state.root, content.threadKey);
    if (existing) return result(focusOn(state, existing.id), "focused_existing", existing.id);
  }
  if (collectPanes(state.root).length >= maxPanesOf(options)) return result(state, "max_panes", null);
  const [paneId, withPane] = allocateId(state, "pane");
  const [splitId, next] = allocateId(withPane, "split");
  const pane: MuxPaneNode = { type: "pane", id: paneId, content };
  const root = splitAtPane(next.root, targetPaneId, pane, placementZone(placement), splitId);
  return result(focusOn({ ...next, root, maximizedPaneId: null }, paneId), "split", paneId);
}

/** Replaces a pane's content. Opening a chat thread that another pane already shows focuses that pane instead. */
export function setPaneContent(state: MuxLayoutState, paneId: string, content: MuxPaneContent): MuxOpResult {
  const pane = findPane(state.root, paneId);
  if (!pane) return result(state, "missing_pane", null);
  if (content.kind === "chat" && content.threadKey !== null) {
    const existing = chatPaneForThread(state.root, content.threadKey);
    if (existing && existing.id !== paneId) return result(focusOn(state, existing.id), "focused_existing", existing.id);
  }
  if (content.kind === "terminal" && !isValidTerminalBinding(content.binding)) return result(state, "noop", null);
  const root = replacePane(state.root, paneId, { ...pane, content });
  return result(reconcile({ ...state, root }), "updated", paneId);
}

export function setDockedTerminalOpen(state: MuxLayoutState, paneId: string, open: boolean): MuxLayoutState {
  const pane = findPane(state.root, paneId);
  if (!pane || pane.content.kind !== "chat" || pane.content.dockedTerminalOpen === open) return state;
  return { ...state, root: replacePane(state.root, paneId, { ...pane, content: { ...pane.content, dockedTerminalOpen: open } }) };
}

/** Rebinds a terminal pane: "linked" follows the last active chat pane, "pinned" stays on one machine and folder. */
export function setTerminalBinding(state: MuxLayoutState, paneId: string, binding: MuxTerminalBinding): MuxLayoutState {
  const pane = findPane(state.root, paneId);
  if (!pane || pane.content.kind !== "terminal" || !isValidTerminalBinding(binding)) return state;
  return { ...state, root: replacePane(state.root, paneId, { ...pane, content: { ...pane.content, binding } }) };
}

/** The thread a "linked" terminal follows: the one shown by the last active chat pane. */
export function resolveLinkedTerminalThreadKey(state: MuxLayoutState): string | null {
  if (state.lastActiveChatPaneId === null) return null;
  const pane = findPane(state.root, state.lastActiveChatPaneId);
  return pane?.content.kind === "chat" ? pane.content.threadKey : null;
}

/**
 * Drag and drop: an edge zone re-splits the target and puts the source on that edge; "center" swaps the two panes.
 * The source keeps its id and gets focus.
 */
export function movePane(state: MuxLayoutState, sourcePaneId: string, targetPaneId: string, zone: MuxDropZone): MuxOpResult {
  const source = findPane(state.root, sourcePaneId);
  if (!source || !findPane(state.root, targetPaneId)) return result(state, "missing_pane", null);
  if (sourcePaneId === targetPaneId) return result(state, "noop", null);
  if (zone === "center") {
    const root = swapPanes(state.root, sourcePaneId, targetPaneId);
    return result(focusOn({ ...state, root, maximizedPaneId: null }, sourcePaneId), "swapped", sourcePaneId);
  }
  const removal = removePaneFromTree(state.root, sourcePaneId);
  if (!removal?.root) return result(state, "noop", null);
  const [splitId, next] = allocateId(state, "split");
  const root = splitAtPane(removal.root, targetPaneId, source, zone, splitId);
  return result(focusOn({ ...next, root, maximizedPaneId: null }, sourcePaneId), "moved", sourcePaneId);
}

function closeResult(
  state: MuxLayoutState,
  action: MuxCloseAction,
  paneId: string | null,
  steps: readonly number[],
  terminalId: string | null = null,
): MuxCloseResult {
  return { state, action, paneId, terminalId, steps };
}

/** Step 6: the last pane is never removed. Real content becomes a launcher (reopenable); a launcher stays. */
function protectLastPane(state: MuxLayoutState, pane: MuxPaneNode): MuxCloseResult {
  if (pane.content.kind === "launcher") return closeResult(state, "protected_last_pane", pane.id, [6]);
  const [launcherId, next] = allocateId(state, "pane");
  const launcher: MuxPaneNode = { type: "pane", id: launcherId, content: LAUNCHER };
  const closedStack = pushClosed(next.closedStack, { pane, anchorPaneId: null, zone: "right", weight: 50 });
  const reset: MuxLayoutState = {
    ...next,
    root: launcher,
    focusedPaneId: launcherId,
    focusStack: [launcherId],
    closedStack,
    maximizedPaneId: null,
    lastActiveChatPaneId: null,
  };
  return closeResult(reset, "reset_last_pane", pane.id, [6]);
}

/**
 * Closes a pane (steps 3-6 of the Cmd+W cascade): removes it and pushes it onto the closed stack (3), unwraps the
 * split it leaves with one child (4), and when it had focus restores the most recently focused remaining pane (5).
 * The last pane is protected (6).
 */
export function closePane(state: MuxLayoutState, paneId: string): MuxCloseResult {
  const pane = findPane(state.root, paneId);
  if (!pane) return closeResult(state, "noop", null, []);
  const removal = removePaneFromTree(state.root, paneId);
  if (!removal?.root) return protectLastPane(state, pane);
  const closedStack = pushClosed(state.closedStack, {
    pane,
    anchorPaneId: removal.anchorPaneId,
    zone: removal.zone,
    weight: removal.weight,
  });
  const remaining = state.focusStack.filter((id) => id !== paneId && findPane(removal.root as MuxNode, id) !== null);
  const focus = state.focusedPaneId === paneId ? (remaining[0] ?? firstPane(removal.root).id) : state.focusedPaneId;
  const next = reconcile({ ...state, root: removal.root, focusStack: remaining, closedStack, focusedPaneId: focus }, focus);
  return closeResult(next, "close_pane", paneId, state.focusedPaneId === paneId ? [3, 4, 5] : [3, 4]);
}

/**
 * Cmd+W on the focused pane, first match wins:
 * 1. a terminal pane with more than one tab closes its active tab;
 * 2. a chat pane with its docked terminal drawer open closes the drawer;
 * 3. otherwise the pane closes and goes onto the closed stack (Cmd+Shift+T),
 * 4. the split it leaves with a single child unwraps,
 * 5. focus returns to the most recently focused remaining pane;
 * 6. the last remaining pane is never closed, so Cmd+W never closes the window: real content resets to a launcher,
 *    a launcher stays as it is.
 */
export function resolveCmdW(state: MuxLayoutState): MuxCloseResult {
  const pane = findPane(state.root, state.focusedPaneId) ?? firstPane(state.root);
  const content = pane.content;
  if (content.kind === "terminal" && content.terminalIds.length > 1) {
    const activeIndex = content.activeTerminalId === null ? -1 : content.terminalIds.indexOf(content.activeTerminalId);
    const closingIndex = activeIndex >= 0 ? activeIndex : content.terminalIds.length - 1;
    const terminalId = content.terminalIds[closingIndex] as string;
    const terminalIds = content.terminalIds.filter((_, index) => index !== closingIndex);
    const activeTerminalId = terminalIds[Math.min(closingIndex, terminalIds.length - 1)] ?? null;
    const root = replacePane(state.root, pane.id, { ...pane, content: { ...content, terminalIds, activeTerminalId } });
    return closeResult({ ...state, root }, "close_terminal_tab", pane.id, [1], terminalId);
  }
  if (content.kind === "chat" && content.dockedTerminalOpen) {
    return closeResult(setDockedTerminalOpen(state, pane.id, false), "close_docked_terminal", pane.id, [2]);
  }
  return closePane(state, pane.id);
}

/**
 * Cmd+Shift+T: reopens the most recently closed pane next to its former neighbour (or the focused pane when that
 * neighbour is gone) with its old id and size. A launcher at that spot is replaced instead of split, and at the pane
 * cap a focused launcher is replaced; a chat thread that is open again elsewhere is focused there.
 */
export function reopenClosedPane(state: MuxLayoutState, options?: MuxLayoutOptions): MuxOpResult {
  const entry = state.closedStack.at(-1);
  if (!entry) return result(state, "empty", null);
  const closedStack = state.closedStack.slice(0, -1);
  const content = entry.pane.content;
  if (content.kind === "chat" && content.threadKey !== null) {
    const existing = chatPaneForThread(state.root, content.threadKey);
    if (existing) return result(focusOn({ ...state, closedStack }, existing.id), "focused_existing", existing.id);
  }
  const anchorId =
    entry.anchorPaneId !== null && findPane(state.root, entry.anchorPaneId) ? entry.anchorPaneId : state.focusedPaneId;
  const anchor = findPane(state.root, anchorId) ?? firstPane(state.root);
  let next: MuxLayoutState = { ...state, closedStack };
  let pane = entry.pane;
  if (findPane(next.root, pane.id)) {
    const [freshId, withId] = allocateId(next, "pane");
    pane = { ...pane, id: freshId };
    next = withId;
  }
  const focused = findPane(state.root, state.focusedPaneId);
  const atCap = collectPanes(state.root).length >= maxPanesOf(options);
  const slot = anchor.content.kind === "launcher" ? anchor : atCap && focused?.content.kind === "launcher" ? focused : null;
  if (slot) {
    const root = replacePane(next.root, slot.id, pane);
    return result(reconcile({ ...next, root }, pane.id), "reopened", pane.id);
  }
  if (atCap) return result(state, "max_panes", null);
  const [splitId, withSplit] = allocateId(next, "split");
  const root = splitAtPane(withSplit.root, anchor.id, pane, entry.zone, splitId, entry.weight);
  return result(focusOn({ ...withSplit, root, maximizedPaneId: null }, pane.id), "reopened", pane.id);
}

function mapSplits(state: MuxLayoutState, fn: (split: MuxSplitNode) => MuxSplitNode): MuxLayoutState {
  const root = mapTree(state.root, (node) => (node.type === "split" ? fn(node) : node));
  return root === state.root ? state : { ...state, root };
}

function sameWeights(a: readonly [number, number], b: readonly [number, number]): boolean {
  return a[0] === b[0] && a[1] === b[1];
}

/** Resize: sets a split's two weights, normalized to sum to 100 with each child at least 18. Invalid input is ignored. */
export function updateSplitWeights(state: MuxLayoutState, splitId: string, weights: readonly number[]): MuxLayoutState {
  if (weights.length !== 2) return state;
  const pair = normalizeWeightPair(weights[0] as number, weights[1] as number);
  if (!pair) return state;
  return mapSplits(state, (split) => (split.id === splitId && !sameWeights(split.weights, pair) ? { ...split, weights: pair } : split));
}

/**
 * Gives every pane under the split (the whole layout when no id is given) an equal share: each split divides its
 * extent by how many panes sit side by side along its direction in each child.
 */
export function equalizeSplitPanes(state: MuxLayoutState, splitId?: string): MuxLayoutState {
  const scope = splitId === undefined ? null : collectSplits(state.root).find((split) => split.id === splitId);
  if (scope === undefined) return state;
  const inScope = new Set((scope === null ? collectSplits(state.root) : collectSplits(scope)).map((split) => split.id));
  return mapSplits(state, (split) => {
    if (!inScope.has(split.id)) return split;
    const pair = normalizeWeightPair(spanAlong(split.children[0], split.direction), spanAlong(split.children[1], split.direction));
    return pair && !sameWeights(split.weights, pair) ? { ...split, weights: pair } : split;
  });
}

/** Maximizes a pane (the focused one by default) or restores the layout when it is already maximized. */
export function toggleMaximizePane(state: MuxLayoutState, paneId: string = state.focusedPaneId): MuxLayoutState {
  if (!findPane(state.root, paneId) || collectPanes(state.root).length < 2) return state;
  if (state.maximizedPaneId === paneId) return { ...state, maximizedPaneId: null };
  return { ...focusOn({ ...state, maximizedPaneId: null }, paneId), maximizedPaneId: paneId };
}

function buildPreset(preset: MuxPreset, panes: readonly MuxPaneNode[], splitIds: readonly string[]): MuxNode {
  const [a, b, c, d] = panes as readonly MuxPaneNode[];
  const split = (id: string, direction: MuxSplitNode["direction"], first: MuxNode, second: MuxNode): MuxSplitNode => ({
    type: "split",
    id,
    direction,
    children: [first, second],
    weights: [50, 50],
  });
  const id = (index: number) => splitIds[index] as string;
  switch (preset) {
    case "single":
      return a as MuxPaneNode;
    case "pair":
      return split(id(0), "horizontal", a as MuxPaneNode, b as MuxPaneNode);
    case "onePlusTwo":
      return split(id(0), "horizontal", a as MuxPaneNode, split(id(1), "vertical", b as MuxPaneNode, c as MuxPaneNode));
    case "quad":
      return split(
        id(0),
        "vertical",
        split(id(1), "horizontal", a as MuxPaneNode, b as MuxPaneNode),
        split(id(2), "horizontal", c as MuxPaneNode, d as MuxPaneNode),
      );
  }
}

/**
 * Rearranges into a preset: existing panes fill its slots in reading order (the focused pane always stays), missing
 * slots get launchers, and panes that do not fit go onto the closed stack.
 */
export function applyPreset(state: MuxLayoutState, preset: MuxPreset): MuxLayoutState {
  const count = MUX_PRESET_PANE_COUNT[preset];
  const panes = collectPanes(state.root);
  const focused = findPane(state.root, state.focusedPaneId) ?? firstPane(state.root);
  let kept = panes.slice(0, count);
  if (!kept.includes(focused)) kept = [...panes.slice(0, count - 1), focused];
  let next = state;
  let closedStack = state.closedStack;
  for (const pane of panes) {
    if (kept.includes(pane)) continue;
    const removal = removePaneFromTree(next.root, pane.id);
    if (!removal?.root) continue;
    closedStack = pushClosed(closedStack, { pane, anchorPaneId: null, zone: "right", weight: 50 });
    next = { ...next, root: removal.root };
  }
  const slots = [...kept];
  while (slots.length < count) {
    const [paneId, withId] = allocateId(next, "pane");
    slots.push({ type: "pane", id: paneId, content: LAUNCHER });
    next = withId;
  }
  const splitIds: string[] = [];
  for (let index = 0; index < count - 1; index += 1) {
    const [splitId, withId] = allocateId(next, "split");
    splitIds.push(splitId);
    next = withId;
  }
  const root = buildPreset(preset, slots, splitIds);
  return reconcile({ ...next, root, closedStack, maximizedPaneId: null }, focused.id);
}

/**
 * Part 7 render budget: only the focused pane streams at 60 fps; other visible panes refresh at 1 fps; panes hidden by
 * a maximized pane or by narrow mode (one pane on screen at a time) pause.
 */
export function computePaneRenderTiers(state: MuxLayoutState, narrowMode: boolean): Map<string, MuxRenderTier> {
  const tiers = new Map<string, MuxRenderTier>();
  const panes = collectPanes(state.root);
  const focused = findPane(state.root, state.focusedPaneId)?.id ?? firstPane(state.root).id;
  const maximized = state.maximizedPaneId !== null && findPane(state.root, state.maximizedPaneId) ? state.maximizedPaneId : null;
  const onlyVisible = maximized ?? (narrowMode ? focused : null);
  for (const pane of panes) {
    if (pane.id === focused && (onlyVisible === null || onlyVisible === focused)) tiers.set(pane.id, "live_60fps");
    else if (onlyVisible === null) tiers.set(pane.id, "visible_1fps");
    else if (pane.id === onlyVisible) tiers.set(pane.id, "live_60fps");
    else tiers.set(pane.id, "paused_0fps");
  }
  return tiers;
}
