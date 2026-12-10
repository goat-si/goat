// Multiplexer layout (Part 7 P1-26, MUX-1): data model and pure tree helpers for the recursive binary split tree that
// lays out Chat and Terminal panes in View Chat. Platform-neutral: no DOM, React, Electron or React Native.
//
// Direction names follow the row/column reading: a "horizontal" split lays its two children out left to right, a
// "vertical" split stacks them top to bottom. Every split has exactly two children and two weights (percent of the
// split's extent) that sum to 100, each at least MUX_MIN_CHILD_WEIGHT.

export type MuxSplitDirection = "horizontal" | "vertical";
export type MuxEdgeZone = "left" | "right" | "top" | "bottom";
export type MuxDropZone = MuxEdgeZone | "center";
export type MuxSplitPlacement = MuxEdgeZone | MuxSplitDirection;

export type MuxTerminalBinding =
  | { readonly mode: "linked" }
  | { readonly mode: "pinned"; readonly machineId: string; readonly cwd: string; readonly threadKey?: string };

export interface ChatPaneContent {
  readonly kind: "chat";
  readonly threadKey: string | null;
  readonly dockedTerminalOpen: boolean;
}

export interface TerminalPaneContent {
  readonly kind: "terminal";
  readonly binding: MuxTerminalBinding;
  readonly activeTerminalId: string | null;
  readonly terminalIds: readonly string[];
}

export interface LauncherPaneContent {
  readonly kind: "launcher";
}

export type MuxPaneContent = ChatPaneContent | TerminalPaneContent | LauncherPaneContent;

export interface MuxPaneNode {
  readonly type: "pane";
  /** Stable for the pane's life: moves, swaps, closes and reopens keep it. */
  readonly id: string;
  readonly content: MuxPaneContent;
}

export interface MuxSplitNode {
  readonly type: "split";
  readonly id: string;
  readonly direction: MuxSplitDirection;
  readonly children: readonly [MuxNode, MuxNode];
  readonly weights: readonly [number, number];
}

export type MuxNode = MuxPaneNode | MuxSplitNode;

/** A closed pane kept for Cmd+Shift+T: where it sat relative to its nearest former neighbour and how large it was. */
export interface MuxClosedPane {
  readonly pane: MuxPaneNode;
  readonly anchorPaneId: string | null;
  readonly zone: MuxEdgeZone;
  readonly weight: number;
}

export interface MuxLayoutState {
  readonly root: MuxNode;
  /** Always names a pane in `root`: the tree never becomes empty. */
  readonly focusedPaneId: string;
  /** Most recently focused first; only ids of panes in `root`. */
  readonly focusStack: readonly string[];
  /** Oldest first; the last entry is what Cmd+Shift+T reopens. */
  readonly closedStack: readonly MuxClosedPane[];
  readonly maximizedPaneId: string | null;
  readonly lastActiveChatPaneId: string | null;
  /** Next number for generated pane and split ids, so reducers stay deterministic. */
  readonly nextId: number;
}

export const MUX_MIN_CHILD_WEIGHT = 18;
export const MUX_DEFAULT_MAX_PANES = 6;
export const MUX_CLOSED_STACK_LIMIT = 20;
/** Generated ids stay far below Number.MAX_SAFE_INTEGER so incrementing never collides; larger stored values are invalid. */
export const MUX_MAX_ID = 1_000_000_000;

/** A caller's pane cap, kept within 1..MUX_DEFAULT_MAX_PANES (the product limit). */
export function clampMaxPanes(value: number | undefined): number {
  return value !== undefined && Number.isInteger(value) && value >= 1 ? Math.min(value, MUX_DEFAULT_MAX_PANES) : MUX_DEFAULT_MAX_PANES;
}

function roundWeight(value: number): number {
  return Math.round(value * 100) / 100;
}

/** Normalizes two raw sizes to percentages summing to 100 with each child at least MUX_MIN_CHILD_WEIGHT. */
export function normalizeWeightPair(first: number, second: number): readonly [number, number] | null {
  if (!Number.isFinite(first) || !Number.isFinite(second) || first < 0 || second < 0) return null;
  const total = first + second;
  if (total <= 0) return null;
  const share = Math.min(100 - MUX_MIN_CHILD_WEIGHT, Math.max(MUX_MIN_CHILD_WEIGHT, (first / total) * 100));
  const a = roundWeight(share);
  return [a, roundWeight(100 - a)];
}

export function collectPanes(node: MuxNode): MuxPaneNode[] {
  if (node.type === "pane") return [node];
  return [...collectPanes(node.children[0]), ...collectPanes(node.children[1])];
}

export function collectSplits(node: MuxNode): MuxSplitNode[] {
  if (node.type === "pane") return [];
  return [node, ...collectSplits(node.children[0]), ...collectSplits(node.children[1])];
}

export function findPane(node: MuxNode, paneId: string): MuxPaneNode | null {
  if (node.type === "pane") return node.id === paneId ? node : null;
  return findPane(node.children[0], paneId) ?? findPane(node.children[1], paneId);
}

export function findSplit(node: MuxNode, splitId: string): MuxSplitNode | null {
  if (node.type === "pane") return null;
  if (node.id === splitId) return node;
  return findSplit(node.children[0], splitId) ?? findSplit(node.children[1], splitId);
}

export function firstPane(node: MuxNode): MuxPaneNode {
  return node.type === "pane" ? node : firstPane(node.children[0]);
}

export function lastPane(node: MuxNode): MuxPaneNode {
  return node.type === "pane" ? node : lastPane(node.children[1]);
}

/** Rebuilds the tree with `fn` applied to every node, bottom up; unchanged subtrees keep their identity. */
export function mapTree(node: MuxNode, fn: (node: MuxNode) => MuxNode): MuxNode {
  if (node.type === "pane") return fn(node);
  const a = mapTree(node.children[0], fn);
  const b = mapTree(node.children[1], fn);
  const next: MuxSplitNode = a === node.children[0] && b === node.children[1] ? node : { ...node, children: [a, b] };
  return fn(next);
}

export function replacePane(root: MuxNode, paneId: string, replacement: MuxNode): MuxNode {
  return mapTree(root, (node) => (node.type === "pane" && node.id === paneId ? replacement : node));
}

export interface MuxPaneRemoval {
  readonly root: MuxNode | null;
  readonly anchorPaneId: string | null;
  readonly zone: MuxEdgeZone;
  readonly weight: number;
}

/**
 * Removes a pane and unwraps the split it leaves with a single child (that child takes the split's place). Reports
 * the nearest pane of the former sibling and the edge the removed pane sat on, so a reopen can put it back.
 */
export function removePaneFromTree(root: MuxNode, paneId: string): MuxPaneRemoval | null {
  if (root.type === "pane") return root.id === paneId ? { root: null, anchorPaneId: null, zone: "right", weight: 50 } : null;
  for (const index of [0, 1] as const) {
    const child = root.children[index];
    const sibling = root.children[index === 0 ? 1 : 0];
    if (child.type === "pane" && child.id === paneId) {
      const horizontal = root.direction === "horizontal";
      const zone: MuxEdgeZone = index === 0 ? (horizontal ? "left" : "top") : horizontal ? "right" : "bottom";
      const anchor = index === 0 ? firstPane(sibling) : lastPane(sibling);
      return { root: sibling, anchorPaneId: anchor.id, zone, weight: root.weights[index] };
    }
    const nested = removePaneFromTree(child, paneId);
    if (nested) {
      const children: [MuxNode, MuxNode] = index === 0 ? [nested.root ?? sibling, sibling] : [sibling, nested.root ?? sibling];
      return { ...nested, root: { ...root, children } };
    }
  }
  return null;
}

export function edgeDirection(zone: MuxEdgeZone): MuxSplitDirection {
  return zone === "left" || zone === "right" ? "horizontal" : "vertical";
}

/** Replaces the target pane with a split holding the target and `pane` on `zone`; `pane` gets `weight` percent. */
export function splitAtPane(
  root: MuxNode,
  targetPaneId: string,
  pane: MuxPaneNode,
  zone: MuxEdgeZone,
  splitId: string,
  weight = 50,
): MuxNode {
  const target = findPane(root, targetPaneId);
  if (!target) return root;
  const before = zone === "left" || zone === "top";
  const pair = normalizeWeightPair(weight, 100 - weight) ?? [50, 50];
  const split: MuxSplitNode = {
    type: "split",
    id: splitId,
    direction: edgeDirection(zone),
    children: before ? [pane, target] : [target, pane],
    weights: before ? [pair[0], pair[1]] : [pair[1], pair[0]],
  };
  return replacePane(root, targetPaneId, split);
}

/** Swaps two panes' positions; each pane keeps its id and content. */
export function swapPanes(root: MuxNode, firstId: string, secondId: string): MuxNode {
  const first = findPane(root, firstId);
  const second = findPane(root, secondId);
  if (!first || !second) return root;
  return mapTree(root, (node) => {
    if (node.type !== "pane") return node;
    if (node.id === firstId) return second;
    if (node.id === secondId) return first;
    return node;
  });
}

/** How many panes sit side by side along `direction` in this subtree (columns for horizontal, rows for vertical). */
export function spanAlong(node: MuxNode, direction: MuxSplitDirection): number {
  if (node.type === "pane") return 1;
  const a = spanAlong(node.children[0], direction);
  const b = spanAlong(node.children[1], direction);
  return node.direction === direction ? a + b : Math.max(a, b);
}

export function chatPaneForThread(root: MuxNode, threadKey: string): MuxPaneNode | null {
  return collectPanes(root).find((pane) => pane.content.kind === "chat" && pane.content.threadKey === threadKey) ?? null;
}

export function isValidTerminalBinding(binding: MuxTerminalBinding): boolean {
  if (binding.mode === "linked") return true;
  if (binding.mode !== "pinned") return false;
  if (typeof binding.machineId !== "string" || binding.machineId.trim() === "") return false;
  if (typeof binding.cwd !== "string" || binding.cwd.trim() === "") return false;
  return binding.threadKey === undefined || (typeof binding.threadKey === "string" && binding.threadKey !== "");
}
