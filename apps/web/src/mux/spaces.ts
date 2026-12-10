// GOAT View Multiplexer Spaces (Part 7 P1-26, MUX-2, D-2026-12-10-A): local client layout state over the MUX-1 split
// engine (@goat2/client muxLayout). The host's model stays flat (threads and terminals); a Space only arranges entities
// the host already has, so nothing here starts, stops or detaches a thread or a PTY. Pure: no DOM, React or storage.
import {
  closePane,
  createMuxLayout,
  focusPane,
  movePane,
  setPaneContent,
  splitPane,
  type MuxDropZone,
  type MuxEdgeZone,
  type MuxLayoutState,
  type MuxNode,
  type MuxPaneContent,
  type MuxPaneNode,
} from "@goat2/client";

export const MUX_MAX_SPACES = 8;
export const SPACE_NAME_PART_MAX = 12;
export const SPACE_AUTONAME_DEBOUNCE_MS = 500;
export const SPACE_UNDO_MS = 6_000;
/** Spaces are a desktop arrangement: below this viewport width (points) the section and the stage stay single-pane. */
export const SPACES_MIN_VIEWPORT = 768;

/** What a pane shows: a thread's chat, or one embedded terminal of a thread (terminals are thread-scoped on the host). */
export type MuxEntity =
  | { readonly kind: "chat"; readonly threadKey: string }
  | {
      readonly kind: "terminal";
      readonly threadKey: string;
      readonly terminalId: string;
      /** The machine that runs the PTY ("local" for this host). */
      readonly machineId: string;
      readonly cwd: string;
    };

export interface MuxSpace {
  readonly id: string;
  readonly name: string;
  /** True once a person renamed it: auto-naming leaves it alone from then on. */
  readonly isCustomName: boolean;
  readonly layoutTree: MuxLayoutState;
  readonly activePaneId: string;
  readonly lastFocusedAt: number;
}

export interface SpacesState {
  readonly spaces: readonly MuxSpace[];
  /** null: the single-pane view (Spaces stay listed in the sidebar). */
  readonly activeSpaceId: string | null;
  readonly nextSpaceNumber: number;
}

export const EMPTY_SPACES: SpacesState = { spaces: [], activeSpaceId: null, nextSpaceNumber: 1 };

export function entityKey(entity: MuxEntity): string {
  return entity.kind === "chat" ? "chat:" + entity.threadKey : "terminal:" + entity.threadKey + "/" + entity.terminalId;
}

export function sameEntity(a: MuxEntity | null, b: MuxEntity | null): boolean {
  return a !== null && b !== null && entityKey(a) === entityKey(b);
}

export function contentOf(entity: MuxEntity): MuxPaneContent {
  if (entity.kind === "chat") return { kind: "chat", threadKey: entity.threadKey, dockedTerminalOpen: false };
  return {
    kind: "terminal",
    binding: { mode: "pinned", machineId: entity.machineId, cwd: entity.cwd, threadKey: entity.threadKey },
    activeTerminalId: entity.terminalId,
    terminalIds: [entity.terminalId],
  };
}

export function entityOfContent(content: MuxPaneContent): MuxEntity | null {
  if (content.kind === "chat") return content.threadKey === null ? null : { kind: "chat", threadKey: content.threadKey };
  if (content.kind !== "terminal" || content.binding.mode !== "pinned") return null;
  const { machineId, cwd, threadKey } = content.binding;
  if (threadKey === undefined || content.activeTerminalId === null) return null;
  return { kind: "terminal", threadKey, terminalId: content.activeTerminalId, machineId, cwd };
}

function panesOf(node: MuxNode): MuxPaneNode[] {
  return node.type === "pane" ? [node] : [...panesOf(node.children[0]), ...panesOf(node.children[1])];
}

function firstPaneOf(node: MuxNode): MuxPaneNode {
  return node.type === "pane" ? node : firstPaneOf(node.children[0]);
}

export function spacePanes(space: MuxSpace): readonly MuxPaneNode[] {
  return panesOf(space.layoutTree.root);
}

export function spaceEntities(space: MuxSpace): readonly MuxEntity[] {
  return spacePanes(space).flatMap((pane) => {
    const entity = entityOfContent(pane.content);
    return entity ? [entity] : [];
  });
}

export function paneForEntity(space: MuxSpace, entity: MuxEntity): string | null {
  const key = entityKey(entity);
  return spacePanes(space).find((pane) => {
    const own = entityOfContent(pane.content);
    return own !== null && entityKey(own) === key;
  })?.id ?? null;
}

export function activeSpace(state: SpacesState): MuxSpace | null {
  return state.spaces.find((space) => space.id === state.activeSpaceId) ?? null;
}

/** The entity of the focused pane of a Space (what the header, right panel and drawer follow). */
export function focusedEntity(space: MuxSpace): MuxEntity | null {
  const pane = spacePanes(space).find((p) => p.id === space.layoutTree.focusedPaneId);
  return pane ? entityOfContent(pane.content) : null;
}

export function spacesVisible(state: SpacesState, viewportWidth: number): boolean {
  return state.spaces.length > 0 && viewportWidth >= SPACES_MIN_VIEWPORT;
}

/** One part of an automatic name: at most SPACE_NAME_PART_MAX characters (an ellipsis takes the last one). */
export function namePart(title: string): string {
  const clean = title.replace(/\s+/g, " ").trim();
  const chars = Array.from(clean);
  return chars.length <= SPACE_NAME_PART_MAX ? clean : chars.slice(0, SPACE_NAME_PART_MAX - 1).join("").trimEnd() + "\u2026";
}

/** "TitleA · TitleB" from the first pane of each side of the root split (a lone pane names itself). */
export function autoSpaceName(space: MuxSpace, titleOf: (entity: MuxEntity) => string): string {
  const root = space.layoutTree.root;
  const roots = root.type === "pane" ? [root] : [firstPaneOf(root.children[0]), firstPaneOf(root.children[1])];
  return roots
    .map((pane) => entityOfContent(pane.content))
    .filter((entity): entity is MuxEntity => entity !== null)
    .map((entity) => namePart(titleOf(entity)))
    .filter((part) => part.length > 0)
    .join(" \u00b7 ");
}

/** Renames every Space still named automatically; the same state when no name changes. */
export function applyAutoNames(state: SpacesState, titleOf: (entity: MuxEntity) => string): SpacesState {
  let changed = false;
  const spaces = state.spaces.map((space) => {
    if (space.isCustomName) return space;
    const name = autoSpaceName(space, titleOf);
    if (name === "" || name === space.name) return space;
    changed = true;
    return { ...space, name };
  });
  return changed ? { ...state, spaces } : state;
}

/** A person's name locks the Space's name; an empty name gives it back to auto-naming. */
export function renameSpace(state: SpacesState, spaceId: string, name: string): SpacesState {
  const clean = name.replace(/\s+/g, " ").trim().slice(0, 64);
  return mapSpace(state, spaceId, (space) =>
    clean === "" ? { ...space, isCustomName: false } : { ...space, name: clean, isCustomName: true });
}

function mapSpace(state: SpacesState, spaceId: string, fn: (space: MuxSpace) => MuxSpace): SpacesState {
  let changed = false;
  const spaces = state.spaces.map((space) => {
    if (space.id !== spaceId) return space;
    const next = fn(space);
    if (next !== space) changed = true;
    return next;
  });
  return changed ? { ...state, spaces } : state;
}

function withLayout(space: MuxSpace, layoutTree: MuxLayoutState, now: number): MuxSpace {
  return { ...space, layoutTree, activePaneId: layoutTree.focusedPaneId, lastFocusedAt: now };
}

export function activateSpace(state: SpacesState, spaceId: string, now: number): SpacesState {
  if (!state.spaces.some((space) => space.id === spaceId)) return state;
  const touched = mapSpace(state, spaceId, (space) => ({ ...space, lastFocusedAt: now }));
  return { ...touched, activeSpaceId: spaceId };
}

export function showSinglePane(state: SpacesState): SpacesState {
  return state.activeSpaceId === null ? state : { ...state, activeSpaceId: null };
}

export function focusSpacePane(state: SpacesState, spaceId: string, paneId: string, now: number): SpacesState {
  return mapSpace(state, spaceId, (space) => {
    const layoutTree = focusPane(space.layoutTree, paneId);
    return layoutTree === space.layoutTree && space.activePaneId === paneId ? space : withLayout(space, layoutTree, now);
  });
}

export type OpenEntityOutcome = "focused_in_space" | "single";

/**
 * A regular click on a sidebar item. Inside the active Space it focuses (and unzooms to) the pane that shows it;
 * anything else switches the stage to the single-pane view and keeps every Space listed as it was.
 */
export function openEntity(state: SpacesState, entity: MuxEntity, now: number): { readonly state: SpacesState; readonly outcome: OpenEntityOutcome } {
  const space = activeSpace(state);
  const paneId = space ? paneForEntity(space, entity) : null;
  if (space && paneId) return { state: focusSpacePane(state, space.id, paneId, now), outcome: "focused_in_space" };
  return { state: showSinglePane(state), outcome: "single" };
}

export type DropOutcome =
  | "created_space"
  | "split"
  | "moved"
  | "swapped"
  | "replaced"
  | "focused_existing"
  | "open_single"
  | "space_cap"
  | "max_panes"
  | "noop";

export interface DropResult {
  readonly state: SpacesState;
  readonly outcome: DropOutcome;
}

export interface SplitDropRequest {
  /** What the dragged item shows. */
  readonly entity: MuxEntity;
  /** The pane id it was dragged from when it is a pane header of the active Space. */
  readonly sourcePaneId?: string | null;
  readonly zone: MuxDropZone;
  /** The pane under the pointer in the active Space; ignored in the single view. */
  readonly targetPaneId?: string | null;
  /** In the single view: what the stage shows now (it becomes the other half of the new Space). */
  readonly singleEntity?: MuxEntity | null;
  /** Pane cap from the stage geometry (min(6, floor(W/320) * floor(H/200))). */
  readonly maxPanes: number;
  readonly now: number;
}

function newSpaceId(state: SpacesState): readonly [string, SpacesState] {
  let n = state.nextSpaceNumber;
  while (state.spaces.some((space) => space.id === "space-" + n)) n++;
  return ["space-" + n, { ...state, nextSpaceNumber: n + 1 }];
}

/**
 * A drop outside every composer. In a Space: an edge splits the target pane (or moves a pane of the same Space there),
 * the center replaces the target (or swaps two panes of the Space); an entity the Space already shows is focused, never
 * duplicated. In the single view an edge creates a Space of the open entity and the dropped one (refused at
 * MUX_MAX_SPACES with "space_cap" so the caller can offer to dissolve the oldest), the center opens the entity.
 */
export function dropOnStage(state: SpacesState, request: SplitDropRequest): DropResult {
  const space = activeSpace(state);
  const options = { maxPanes: Math.max(1, request.maxPanes) };
  if (!space) {
    const single = request.singleEntity ?? null;
    if (request.zone === "center" || single === null || sameEntity(single, request.entity)) {
      return { state, outcome: request.zone === "center" || single === null ? "open_single" : "noop" };
    }
    if (state.spaces.length >= MUX_MAX_SPACES) return { state, outcome: "space_cap" };
    if (options.maxPanes < 2) return { state, outcome: "max_panes" };
    const base = createMuxLayout(contentOf(single));
    const split = splitPane(base, base.focusedPaneId, request.zone, contentOf(request.entity), options);
    if (split.outcome !== "split") return { state, outcome: "noop" };
    const [id, numbered] = newSpaceId(state);
    const created: MuxSpace = {
      id,
      name: "",
      isCustomName: false,
      layoutTree: split.state,
      activePaneId: split.state.focusedPaneId,
      lastFocusedAt: request.now,
    };
    return { state: { ...numbered, spaces: [...numbered.spaces, created], activeSpaceId: id }, outcome: "created_space" };
  }
  const target = request.targetPaneId ?? space.layoutTree.focusedPaneId;
  const source = request.sourcePaneId && spacePanes(space).some((p) => p.id === request.sourcePaneId) ? request.sourcePaneId : null;
  const existing = paneForEntity(space, request.entity);
  const apply = (layoutTree: MuxLayoutState, outcome: DropOutcome): DropResult => ({
    state: mapSpace(state, space.id, (s) => withLayout(s, layoutTree, request.now)),
    outcome,
  });
  if (source !== null) {
    if (source === target) return { state, outcome: "noop" };
    const moved = movePane(space.layoutTree, source, target, request.zone);
    if (moved.outcome !== "moved" && moved.outcome !== "swapped") return { state, outcome: "noop" };
    return apply(moved.state, moved.outcome);
  }
  if (existing !== null) return apply(focusPane(space.layoutTree, existing), "focused_existing");
  if (request.zone === "center") {
    const replaced = setPaneContent(space.layoutTree, target, contentOf(request.entity));
    return replaced.outcome === "updated" ? apply(focusPane(replaced.state, target), "replaced") : { state, outcome: "noop" };
  }
  const split = splitPane(space.layoutTree, target, request.zone as MuxEdgeZone, contentOf(request.entity), options);
  if (split.outcome === "max_panes") return { state, outcome: "max_panes" };
  if (split.outcome === "focused_existing") return apply(split.state, "focused_existing");
  return split.outcome === "split" ? apply(split.state, "split") : { state, outcome: "noop" };
}

/** The least recently focused Space: the one "Dissolve oldest Space and split" removes. */
export function oldestSpace(state: SpacesState): MuxSpace | null {
  let oldest: MuxSpace | null = null;
  for (const space of state.spaces) if (oldest === null || space.lastFocusedAt < oldest.lastFocusedAt) oldest = space;
  return oldest;
}

/** What Undo puts back: the dissolved Spaces at their places, and which one was on screen. */
export interface SpacesUndo {
  readonly removed: ReadonlyArray<{ readonly index: number; readonly space: MuxSpace }>;
  readonly activeSpaceId: string | null;
}

export interface DissolveResult {
  readonly state: SpacesState;
  readonly undo: SpacesUndo | null;
  /** The entity the single view shows afterwards (the dissolved Space's focused pane), when one was on screen. */
  readonly singleEntity: MuxEntity | null;
}

function dissolveWhere(state: SpacesState, pick: (space: MuxSpace) => boolean): DissolveResult {
  const removed = state.spaces.flatMap((space, index) => (pick(space) ? [{ index, space }] : []));
  if (removed.length === 0) return { state, undo: null, singleEntity: null };
  const shown = removed.find(({ space }) => space.id === state.activeSpaceId)?.space ?? null;
  return {
    state: {
      ...state,
      spaces: state.spaces.filter((space) => !pick(space)),
      activeSpaceId: shown ? null : state.activeSpaceId,
    },
    undo: { removed, activeSpaceId: state.activeSpaceId },
    singleEntity: shown ? focusedEntity(shown) : null,
  };
}

/** Removes one Space from the list. Its threads and PTYs keep running: only the arrangement goes (Undo restores it). */
export function dissolveSpace(state: SpacesState, spaceId: string): DissolveResult {
  return dissolveWhere(state, (space) => space.id === spaceId);
}

export function dissolveAllSpaces(state: SpacesState): DissolveResult {
  return dissolveWhere(state, () => true);
}

/** Puts dissolved Spaces back where they were, skipping ids that exist again and never passing MUX_MAX_SPACES. */
export function undoDissolve(state: SpacesState, undo: SpacesUndo): SpacesState {
  const spaces = [...state.spaces];
  let restoredActive = false;
  for (const { index, space } of [...undo.removed].sort((a, b) => a.index - b.index)) {
    if (spaces.length >= MUX_MAX_SPACES || spaces.some((s) => s.id === space.id)) continue;
    spaces.splice(Math.min(index, spaces.length), 0, space);
    if (space.id === undo.activeSpaceId) restoredActive = true;
  }
  if (spaces.length === state.spaces.length) return state;
  return { ...state, spaces, activeSpaceId: restoredActive ? undo.activeSpaceId : state.activeSpaceId };
}

export interface DetachResult {
  readonly state: SpacesState;
  /** Set when the Space had two panes and dissolved: what the single view shows now. */
  readonly dissolvedTo: MuxEntity | null;
  readonly dissolved: boolean;
}

/**
 * Closing a pane (Cmd+W or its ×) detaches it from the Space only: the thread or PTY keeps running. A Space left with
 * one pane dissolves into the single view of that pane.
 */
export function detachPane(state: SpacesState, spaceId: string, paneId: string, now: number): DetachResult {
  const space = state.spaces.find((s) => s.id === spaceId);
  if (!space || !spacePanes(space).some((p) => p.id === paneId)) return { state, dissolvedTo: null, dissolved: false };
  const closed = closePane(space.layoutTree, paneId);
  const remaining = panesOf(closed.state.root).filter((pane) => entityOfContent(pane.content) !== null);
  if (closed.action !== "close_pane" || remaining.length <= 1) {
    const last = remaining[0] ? entityOfContent(remaining[0].content) : null;
    const spaces = state.spaces.filter((s) => s.id !== spaceId);
    const activeSpaceId = state.activeSpaceId === spaceId ? null : state.activeSpaceId;
    return { state: { ...state, spaces, activeSpaceId }, dissolvedTo: state.activeSpaceId === spaceId ? last : null, dissolved: true };
  }
  return { state: mapSpace(state, spaceId, (s) => withLayout(s, closed.state, now)), dissolvedTo: null, dissolved: false };
}

export interface ReconcileFacts {
  /** false only when the host is caught up and the thread is gone (deleted or archived); null while unknown. */
  readonly threadExists: (threadKey: string) => boolean | null;
  /** false only when the thread's terminal list answered without this terminal (expired or closed); null while unknown. */
  readonly terminalExists: (threadKey: string, terminalId: string) => boolean | null;
  /** The pane's machine is offline: its panes are kept (an offline card) and never pruned. */
  readonly machineOffline: (entity: MuxEntity) => boolean;
}

/** Restart reconcile: drops panes of deleted threads and expired terminals; Spaces left with one pane dissolve. */
export function reconcileSpaces(state: SpacesState, facts: ReconcileFacts): SpacesState {
  let next = state;
  for (const space of state.spaces) {
    for (const pane of spacePanes(space)) {
      const entity = entityOfContent(pane.content);
      if (!entity || facts.machineOffline(entity)) continue;
      const gone = facts.threadExists(entity.threadKey) === false
        || (entity.kind === "terminal" && facts.terminalExists(entity.threadKey, entity.terminalId) === false);
      if (!gone) continue;
      if (!next.spaces.some((s) => s.id === space.id)) break;
      next = detachPane(next, space.id, pane.id, space.lastFocusedAt).state;
    }
  }
  return next;
}

