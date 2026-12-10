// Multiplexer layout persistence (Part 7 P1-26, MUX-1): versioned JSON with full schema validation. Anything stored
// is untrusted: a corrupted, truncated or hand-edited value falls back to a clean layout instead of throwing.
import { createMuxLayout } from "./muxLayout.ts";
import {
  clampMaxPanes,
  collectPanes,
  findPane,
  firstPane,
  isValidTerminalBinding,
  mapTree,
  MUX_CLOSED_STACK_LIMIT,
  MUX_MAX_ID,
  normalizeWeightPair,
  type MuxClosedPane,
  type MuxEdgeZone,
  type MuxLayoutState,
  type MuxNode,
  type MuxPaneContent,
  type MuxPaneNode,
  type MuxTerminalBinding,
} from "./muxLayoutTree.ts";

export const MUX_LAYOUT_SCHEMA = "goat2.mux-layout";
export const MUX_LAYOUT_VERSION = 1;
const MAX_SERIALIZED_LENGTH = 256 * 1024;
const MAX_TREE_DEPTH = 16;
const MAX_TERMINAL_TABS = 64;
const EDGE_ZONES: readonly MuxEdgeZone[] = ["left", "right", "top", "bottom"];

export interface MuxDeserializeOptions {
  readonly maxPanes?: number;
  /** Layout to use when the stored value is missing or invalid; defaults to createMuxLayout(). */
  readonly fallback?: () => MuxLayoutState;
}

export function serializeMuxLayout(state: MuxLayoutState): string {
  return JSON.stringify({ schema: MUX_LAYOUT_SCHEMA, version: MUX_LAYOUT_VERSION, layout: state });
}

/** Parses a stored layout; returns the fallback (a clean single-pane layout by default) for anything invalid. */
export function deserializeMuxLayout(raw: string | null | undefined, options?: MuxDeserializeOptions): MuxLayoutState {
  const fallback = options?.fallback ?? (() => createMuxLayout());
  if (typeof raw !== "string" || raw.length === 0 || raw.length > MAX_SERIALIZED_LENGTH) return fallback();
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    return fallback();
  }
  if (!isRecord(value) || value.schema !== MUX_LAYOUT_SCHEMA || value.version !== MUX_LAYOUT_VERSION) return fallback();
  return parseMuxLayout(value.layout, options) ?? fallback();
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function nonEmptyString(value: unknown): value is string {
  return typeof value === "string" && value.length > 0;
}

function parseBinding(value: unknown): MuxTerminalBinding | null {
  if (!isRecord(value)) return null;
  if (value.mode === "linked") return { mode: "linked" };
  if (value.mode !== "pinned" || !nonEmptyString(value.machineId) || !nonEmptyString(value.cwd)) return null;
  const base = { mode: "pinned" as const, machineId: value.machineId, cwd: value.cwd };
  if (value.threadKey !== undefined && !nonEmptyString(value.threadKey)) return null;
  const binding: MuxTerminalBinding = value.threadKey === undefined ? base : { ...base, threadKey: value.threadKey };
  return isValidTerminalBinding(binding) ? binding : null;
}

function parseContent(value: unknown): MuxPaneContent | null {
  if (!isRecord(value)) return null;
  switch (value.kind) {
    case "launcher":
      return { kind: "launcher" };
    case "chat": {
      const threadKey = value.threadKey === null ? null : nonEmptyString(value.threadKey) ? value.threadKey : undefined;
      if (threadKey === undefined || typeof value.dockedTerminalOpen !== "boolean") return null;
      return { kind: "chat", threadKey, dockedTerminalOpen: value.dockedTerminalOpen };
    }
    case "terminal": {
      const binding = parseBinding(value.binding);
      if (!binding || !Array.isArray(value.terminalIds) || value.terminalIds.length > MAX_TERMINAL_TABS) return null;
      const terminalIds = value.terminalIds.filter(nonEmptyString).filter((id, index, all) => all.indexOf(id) === index);
      if (terminalIds.length !== value.terminalIds.length) return null;
      const active = value.activeTerminalId;
      if (active !== null && !nonEmptyString(active)) return null;
      const activeTerminalId = active !== null && terminalIds.includes(active) ? active : (terminalIds[0] ?? null);
      return { kind: "terminal", binding, terminalIds, activeTerminalId };
    }
    default:
      return null;
  }
}

function parsePane(value: unknown, ids: Set<string>): MuxPaneNode | null {
  if (!isRecord(value) || value.type !== "pane" || !nonEmptyString(value.id) || ids.has(value.id)) return null;
  const content = parseContent(value.content);
  if (!content) return null;
  ids.add(value.id);
  return { type: "pane", id: value.id, content };
}

function parseNode(value: unknown, depth: number, ids: Set<string>): MuxNode | null {
  if (depth > MAX_TREE_DEPTH || !isRecord(value)) return null;
  if (value.type === "pane") return parsePane(value, ids);
  if (value.type !== "split" || !nonEmptyString(value.id) || ids.has(value.id)) return null;
  if (value.direction !== "horizontal" && value.direction !== "vertical") return null;
  if (!Array.isArray(value.children) || value.children.length !== 2) return null;
  if (!Array.isArray(value.weights) || value.weights.length !== 2) return null;
  const [w0, w1] = value.weights as unknown[];
  if (typeof w0 !== "number" || typeof w1 !== "number") return null;
  const weights = normalizeWeightPair(w0, w1);
  if (!weights) return null;
  ids.add(value.id);
  const first = parseNode(value.children[0], depth + 1, ids);
  const second = first ? parseNode(value.children[1], depth + 1, ids) : null;
  if (!first || !second) return null;
  return { type: "split", id: value.id, direction: value.direction, children: [first, second], weights };
}

function parseClosed(value: unknown, ids: Set<string>): MuxClosedPane | null {
  if (!isRecord(value)) return null;
  const scratch = new Set(ids);
  const pane = parsePane(value.pane, scratch);
  if (!pane || pane.content.kind === "launcher") return null;
  const zone = EDGE_ZONES.find((edge) => edge === value.zone) ?? "right";
  const anchorPaneId = nonEmptyString(value.anchorPaneId) ? value.anchorPaneId : null;
  const weight = typeof value.weight === "number" && Number.isFinite(value.weight) && value.weight > 0 && value.weight < 100 ? value.weight : 50;
  ids.add(pane.id);
  return { pane, anchorPaneId, zone, weight };
}

function idNumber(id: string): number {
  const match = /-(\d+)$/u.exec(id);
  return match ? Number(match[1]) : 0;
}

/** One pane per chat thread: a later pane that repeats a thread becomes an empty chat. */
function dedupeChatThreads(root: MuxNode): MuxNode {
  const seen = new Set<string>();
  return mapTree(root, (node) => {
    if (node.type !== "pane" || node.content.kind !== "chat" || node.content.threadKey === null) return node;
    if (!seen.has(node.content.threadKey)) {
      seen.add(node.content.threadKey);
      return node;
    }
    return { ...node, content: { ...node.content, threadKey: null } };
  });
}

/** Validates a decoded layout object; null when the tree itself is unusable. Repairable bookkeeping is repaired. */
export function parseMuxLayout(value: unknown, options?: Pick<MuxDeserializeOptions, "maxPanes">): MuxLayoutState | null {
  if (!isRecord(value)) return null;
  const ids = new Set<string>();
  const parsedRoot = parseNode(value.root, 0, ids);
  if (!parsedRoot) return null;
  const root = dedupeChatThreads(parsedRoot);
  const maxPanes = clampMaxPanes(options?.maxPanes);
  const panes = collectPanes(root);
  if (panes.length > maxPanes) return null;
  const isPane = (id: unknown): id is string => typeof id === "string" && findPane(root, id) !== null;
  const focusStack = (Array.isArray(value.focusStack) ? value.focusStack : []).filter(
    (id, index, all): id is string => isPane(id) && all.indexOf(id) === index,
  );
  const focusedPaneId = isPane(value.focusedPaneId) ? value.focusedPaneId : (focusStack[0] ?? firstPane(root).id);
  const closedStack: MuxClosedPane[] = [];
  for (const entry of Array.isArray(value.closedStack) ? value.closedStack.slice(-MUX_CLOSED_STACK_LIMIT) : []) {
    const parsed = parseClosed(entry, ids);
    if (parsed) closedStack.push(parsed);
  }
  const maximizedPaneId = isPane(value.maximizedPaneId) && panes.length > 1 ? value.maximizedPaneId : null;
  const lastActiveChatPaneId =
    isPane(value.lastActiveChatPaneId) && findPane(root, value.lastActiveChatPaneId)?.content.kind === "chat"
      ? value.lastActiveChatPaneId
      : null;
  const storedNext = typeof value.nextId === "number" && Number.isSafeInteger(value.nextId) && value.nextId > 0 ? value.nextId : 1;
  const nextId = Math.max(storedNext, ...[...ids].map((id) => idNumber(id) + 1));
  if (!Number.isSafeInteger(nextId) || nextId > MUX_MAX_ID) return null;
  return {
    root,
    focusedPaneId,
    focusStack: [focusedPaneId, ...focusStack.filter((id) => id !== focusedPaneId)],
    closedStack,
    maximizedPaneId: maximizedPaneId === focusedPaneId ? maximizedPaneId : null,
    lastActiveChatPaneId,
    nextId,
  };
}
