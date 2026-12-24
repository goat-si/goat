// Spaces store (Part 7 P1-26, MUX-2): the one SpacesState of this window, persisted in localStorage (v1 schema), with
// the debounced auto-naming, the 6-second Undo after a dissolve and the 8-Space cap notice. Timers and storage are
// injected so tests drive them; the app uses createBrowserSpacesStore().
import { useSyncExternalStore } from "react";
import { equalizeSplitPanes, movePane, parseMuxLayout, toggleMaximizePane, updateSplitWeights, type MuxLayoutState } from "@goat2/client";
import {
  activateSpace,
  detachPane,
  dissolveAllSpaces,
  dissolveSpace,
  dropOnStage,
  EMPTY_SPACES,
  entityOfContent,
  MUX_MAX_SPACES,
  oldestSpace,
  openEntity,
  renameSpace,
  showSinglePane,
  SPACE_AUTONAME_DEBOUNCE_MS,
  SPACE_UNDO_MS,
  spacePanes,
  undoDissolve,
  applyAutoNames,
  reconcileSpaces,
  focusSpacePane,
  type DetachResult,
  type DropResult,
  type MuxEntity,
  type MuxSpace,
  type ReconcileFacts,
  type SpacesState,
  type SpacesUndo,
  type SplitDropRequest,
} from "./spaces.ts";

import { SPACES_STORAGE_KEY } from "./spacesStorageKey.ts";
import { asRecord as record } from "~/lib/records.ts";

export { SPACES_STORAGE_KEY };
export const SPACES_SCHEMA = "goat.spaces";
export const SPACES_VERSION = 1;
const MAX_STORED_LENGTH = 512 * 1024;

export type SpacesNotice =
  | { readonly id: number; readonly kind: "undo"; readonly count: number; readonly undo: SpacesUndo; readonly expiresAt: number }
  | { readonly id: number; readonly kind: "cap"; readonly request: SplitDropRequest };

export interface SpacesSnapshot {
  readonly spaces: SpacesState;
  readonly notice: SpacesNotice | null;
}

export function serializeSpaces(state: SpacesState): string {
  return JSON.stringify({
    schema: SPACES_SCHEMA,
    version: SPACES_VERSION,
    activeSpaceId: state.activeSpaceId,
    nextSpaceNumber: state.nextSpaceNumber,
    spaces: state.spaces.map((space) => ({
      id: space.id,
      name: space.name,
      isCustomName: space.isCustomName,
      layoutTree: space.layoutTree,
      activePaneId: space.activePaneId,
      lastFocusedAt: space.lastFocusedAt,
    })),
  });
}

function parseSpace(value: unknown): MuxSpace | null {
  const v = record(value);
  if (!v || typeof v.id !== "string" || v.id === "" || typeof v.name !== "string" || typeof v.isCustomName !== "boolean") return null;
  if (typeof v.lastFocusedAt !== "number" || !Number.isFinite(v.lastFocusedAt)) return null;
  const layoutTree: MuxLayoutState | null = parseMuxLayout(v.layoutTree);
  if (!layoutTree) return null;
  const space: MuxSpace = {
    id: v.id,
    name: v.name.slice(0, 64),
    isCustomName: v.isCustomName,
    layoutTree,
    activePaneId: layoutTree.focusedPaneId,
    lastFocusedAt: v.lastFocusedAt,
  };
  // A Space is two or more panes that show something; anything less is not worth restoring.
  return spacePanes(space).filter((pane) => entityOfContent(pane.content) !== null).length >= 2 ? space : null;
}

/** Stored Spaces are untrusted: a bad value gives no Spaces, a bad Space is dropped, at most MUX_MAX_SPACES are kept. */
export function parseSpaces(raw: string | null): SpacesState {
  if (typeof raw !== "string" || raw === "" || raw.length > MAX_STORED_LENGTH) return EMPTY_SPACES;
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    return EMPTY_SPACES;
  }
  const v = record(value);
  if (!v || v.schema !== SPACES_SCHEMA || v.version !== SPACES_VERSION || !Array.isArray(v.spaces)) return EMPTY_SPACES;
  const spaces: MuxSpace[] = [];
  for (const item of v.spaces) {
    const space = parseSpace(item);
    if (space && !spaces.some((s) => s.id === space.id) && spaces.length < MUX_MAX_SPACES) spaces.push(space);
  }
  const activeSpaceId = typeof v.activeSpaceId === "string" && spaces.some((s) => s.id === v.activeSpaceId) ? v.activeSpaceId : null;
  const stored = typeof v.nextSpaceNumber === "number" && Number.isInteger(v.nextSpaceNumber) && v.nextSpaceNumber > 0 && v.nextSpaceNumber < 1e9
    ? v.nextSpaceNumber : 1;
  return { spaces, activeSpaceId, nextSpaceNumber: stored };
}

export interface SpacesStoreDeps {
  readonly storage: Pick<Storage, "getItem" | "setItem" | "removeItem"> | null;
  readonly now: () => number;
  readonly setTimer: (fn: () => void, ms: number) => unknown;
  readonly clearTimer: (handle: unknown) => void;
}

export type SpacesStore = ReturnType<typeof createSpacesStore>;

export function createSpacesStore(deps: SpacesStoreDeps) {
  let snapshot: SpacesSnapshot = { spaces: readStored(), notice: null };
  let noticeId = 0;
  let undoTimer: unknown = null;
  let nameTimer: unknown = null;
  let titleOf: ((entity: MuxEntity) => string) | null = null;
  const listeners = new Set<() => void>();

  function readStored(): SpacesState {
    try {
      return parseSpaces(deps.storage?.getItem(SPACES_STORAGE_KEY) ?? null);
    } catch {
      return EMPTY_SPACES;
    }
  }

  function persist(state: SpacesState) {
    try {
      if (state.spaces.length === 0) deps.storage?.removeItem(SPACES_STORAGE_KEY);
      else deps.storage?.setItem(SPACES_STORAGE_KEY, serializeSpaces(state));
    } catch {
      // Storage full or unavailable: the Spaces still work for this window.
    }
  }

  function emit(next: SpacesSnapshot) {
    if (next === snapshot) return;
    const spacesChanged = next.spaces !== snapshot.spaces;
    snapshot = next;
    if (spacesChanged) persist(next.spaces);
    for (const listener of listeners) listener();
  }

  function setSpaces(spaces: SpacesState) {
    if (spaces !== snapshot.spaces) emit({ ...snapshot, spaces });
  }

  function setNotice(notice: SpacesNotice | null) {
    if (undoTimer !== null) {
      deps.clearTimer(undoTimer);
      undoTimer = null;
    }
    emit({ ...snapshot, notice });
    if (notice?.kind === "undo") {
      undoTimer = deps.setTimer(() => {
        undoTimer = null;
        if (snapshot.notice?.id === notice.id) emit({ ...snapshot, notice: null });
      }, SPACE_UNDO_MS);
    }
  }

  function scheduleAutoName() {
    if (titleOf === null) return;
    if (nameTimer !== null) deps.clearTimer(nameTimer);
    nameTimer = deps.setTimer(() => {
      nameTimer = null;
      if (titleOf) setSpaces(applyAutoNames(snapshot.spaces, titleOf));
    }, SPACE_AUTONAME_DEBOUNCE_MS);
  }

  function update(fn: (state: SpacesState) => SpacesState) {
    const before = snapshot.spaces;
    setSpaces(fn(before));
    if (snapshot.spaces !== before) scheduleAutoName();
  }

  function dissolved(result: { readonly state: SpacesState; readonly undo: SpacesUndo | null }) {
    if (!result.undo) return;
    setSpaces(result.state);
    setNotice({ id: ++noticeId, kind: "undo", count: result.undo.removed.length, undo: result.undo, expiresAt: deps.now() + SPACE_UNDO_MS });
  }

  function updateLayout(spaceId: string, fn: (layout: MuxLayoutState) => MuxLayoutState) {
    update((state) => {
      let changed = false;
      const spaces = state.spaces.map((space) => {
        if (space.id !== spaceId) return space;
        const layoutTree = fn(space.layoutTree);
        if (layoutTree === space.layoutTree) return space;
        changed = true;
        return { ...space, layoutTree, activePaneId: layoutTree.focusedPaneId };
      });
      return changed ? { ...state, spaces } : state;
    });
  }

  return {
    getSnapshot: () => snapshot,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    /** Titles for auto-naming; a change of titles (or of any layout) renames 500ms after the last change. */
    setTitleSource(source: (entity: MuxEntity) => string) {
      titleOf = source;
      scheduleAutoName();
    },
    drop(request: Omit<SplitDropRequest, "now">): DropResult {
      const full = { ...request, now: deps.now() };
      const result = dropOnStage(snapshot.spaces, full);
      if (result.outcome === "space_cap") setNotice({ id: ++noticeId, kind: "cap", request: full });
      else update(() => result.state);
      return result;
    },
    /** The cap notice's one action: dissolve the least recently focused Space, then make the split it refused. */
    dissolveOldestAndDrop(): DropResult | null {
      const notice = snapshot.notice;
      const oldest = oldestSpace(snapshot.spaces);
      if (notice?.kind !== "cap" || !oldest) return null;
      const removed = dissolveSpace(snapshot.spaces, oldest.id);
      const result = dropOnStage(removed.state, { ...notice.request, now: deps.now() });
      setNotice(null);
      update(() => result.state);
      return result;
    },
    open(entity: MuxEntity) {
      const result = openEntity(snapshot.spaces, entity, deps.now());
      update(() => result.state);
      return result.outcome;
    },
    activate(spaceId: string) { update((s) => activateSpace(s, spaceId, deps.now())); },
    showSingle() { update(showSinglePane); },
    focusPane(spaceId: string, paneId: string) { update((s) => focusSpacePane(s, spaceId, paneId, deps.now())); },
    detach(spaceId: string, paneId: string): DetachResult {
      const result = detachPane(snapshot.spaces, spaceId, paneId, deps.now());
      update(() => result.state);
      return result;
    },
    dissolve(spaceId: string) {
      const result = dissolveSpace(snapshot.spaces, spaceId);
      dissolved(result);
      return result;
    },
    dissolveAll() {
      const result = dissolveAllSpaces(snapshot.spaces);
      dissolved(result);
      return result;
    },
    undo() {
      const notice = snapshot.notice;
      if (notice?.kind !== "undo") return;
      setSpaces(undoDissolve(snapshot.spaces, notice.undo));
      setNotice(null);
    },
    dismissNotice() { setNotice(null); },
    rename(spaceId: string, name: string) { update((s) => renameSpace(s, spaceId, name)); },
    updateLayout,
    toggleZoom(spaceId: string, paneId?: string) { updateLayout(spaceId, (layout) => toggleMaximizePane(layout, paneId)); },
    /** Two panes trade places; the first keeps the focus. */
    swapPanes(spaceId: string, paneId: string, otherId: string) { updateLayout(spaceId, (layout) => movePane(layout, paneId, otherId, "center").state); },
    equalize(spaceId: string) { updateLayout(spaceId, (layout) => equalizeSplitPanes(layout)); },
    setSplitWeights(spaceId: string, splitId: string, weights: readonly number[]) {
      updateLayout(spaceId, (layout) => updateSplitWeights(layout, splitId, weights));
    },
    reconcile(facts: ReconcileFacts) { update((s) => reconcileSpaces(s, facts)); },
  };
}

function browserStorage(): Storage | null {
  try {
    return typeof window !== "undefined" && typeof window.localStorage !== "undefined" ? window.localStorage : null;
  } catch {
    return null;
  }
}

export function createBrowserSpacesStore(): SpacesStore {
  return createSpacesStore({
    storage: browserStorage(),
    now: () => Date.now(),
    setTimer: (fn, ms) => setTimeout(fn, ms),
    clearTimer: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
  });
}

let browserStore: SpacesStore | null = null;

/** The window's Spaces store (created on first use, so tests that never open the stage never touch storage). */
export function spacesStore(): SpacesStore {
  browserStore ??= createBrowserSpacesStore();
  return browserStore;
}

export function useSpaces(store: SpacesStore = spacesStore()): SpacesSnapshot {
  return useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
}

