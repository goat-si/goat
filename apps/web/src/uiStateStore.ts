// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/uiStateStore.ts @916b5cc. Only the changed-files expansion the lifted rows read, and (wp8) the last-visited times the thread sidebar rows read (filled from GOAT 2's read marks by the sidebar seam); kept in memory (GOAT 2 ui-state is apps/web/src/ui-state).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { create } from "zustand";
import { normalizeProjectPathForComparison } from "@goat2/client/path";

/** v1 uiStateStore.ts:76-81, verbatim (CommandPaletteLookups keys a project's manual order by it too). */
const LEGACY_PROJECT_CWD_PREFERENCE_PREFIX = "legacy-project-cwd:";
export function legacyProjectCwdPreferenceKey(cwd: string): string {
  return `${LEGACY_PROJECT_CWD_PREFERENCE_PREFIX}${normalizeProjectPathForComparison(cwd)}`;
}

export interface Goat2UiStateActions {
  readonly setThreadChangedFilesExpanded: (threadId: string, turnId: string, expanded: boolean) => void;
  readonly markThreadVisited: (threadId: string, visitedAt: string) => void;
}

interface Goat2UiStateStore extends Goat2UiStateActions {
  readonly threadLastVisitedAtById: Readonly<Record<string, string>>;
  readonly threadChangedFilesExpandedById: Readonly<Record<string, Readonly<Record<string, boolean>>>>;
  /** Lane F (draft hero project picker, CommandPaletteLookups): v1's manual project order; GOAT 2 keeps none yet. */
  readonly projectOrder: ReadonlyArray<string>;
}

const setThreadChangedFilesExpanded: Goat2UiStateActions["setThreadChangedFilesExpanded"] = (threadId, turnId, expanded) =>
  useUiStateStore.setState((state) => ({
    threadChangedFilesExpandedById: {
      ...state.threadChangedFilesExpandedById,
      [threadId]: { ...state.threadChangedFilesExpandedById[threadId], [turnId]: expanded },
    },
  }));

const markThreadVisited: Goat2UiStateActions["markThreadVisited"] = (threadId, visitedAt) =>
  useUiStateStore.setState((state) => {
    const nextMs = Date.parse(visitedAt);
    if (!Number.isFinite(nextMs)) return state;
    const prev = state.threadLastVisitedAtById[threadId];
    if (prev && Number.isFinite(Date.parse(prev)) && Date.parse(prev) >= nextMs) return state;
    return {
      threadLastVisitedAtById: { ...state.threadLastVisitedAtById, [threadId]: visitedAt },
    };
  });

/** Frozen static action bundle separated from reactive UI state (H-21). */
export const uiStateActions: Readonly<Goat2UiStateActions> = Object.freeze({
  setThreadChangedFilesExpanded,
  markThreadVisited,
});

export const useUiStateStore = create<Goat2UiStateStore>(() => ({
  threadLastVisitedAtById: {},
  threadChangedFilesExpandedById: {},
  projectOrder: [],
  setThreadChangedFilesExpanded: uiStateActions.setThreadChangedFilesExpanded,
  markThreadVisited: uiStateActions.markThreadVisited,
}));
