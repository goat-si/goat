// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/uiStateStore.ts @916b5cc. Only the changed-files expansion the lifted rows read, and (wp8) the last-visited times the thread sidebar rows read (filled from GOAT 2's read marks by the sidebar seam); kept in memory (GOAT 2 ui-state is apps/web/src/ui-state).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { create } from "zustand";
import { useShallow } from "zustand/react/shallow";
import { normalizeProjectPathForComparison } from "./projectPathKey";

/** v1 uiStateStore.ts:76-81, verbatim (CommandPaletteLookups keys a project's manual order by it too). */
const LEGACY_PROJECT_CWD_PREFERENCE_PREFIX = "legacy-project-cwd:";
export function legacyProjectCwdPreferenceKey(cwd: string): string {
  return `${LEGACY_PROJECT_CWD_PREFERENCE_PREFIX}${normalizeProjectPathForComparison(cwd)}`;
}

interface Goat2UiStateStore {
  readonly threadLastVisitedAtById: Readonly<Record<string, string>>;
  readonly threadChangedFilesExpandedById: Readonly<Record<string, Readonly<Record<string, boolean>>>>;
  /** Lane F (draft hero project picker, CommandPaletteLookups): v1's manual project order; GOAT 2 keeps none yet. */
  readonly projectOrder: ReadonlyArray<string>;
  readonly setThreadChangedFilesExpanded: (threadId: string, turnId: string, expanded: boolean) => void;
  readonly markThreadVisited: (threadId: string, visitedAt: string) => void;
}

export const useUiStateStore = create<Goat2UiStateStore>((set) => ({
  threadLastVisitedAtById: {},
  threadChangedFilesExpandedById: {},
  projectOrder: [],
  setThreadChangedFilesExpanded: (threadId, turnId, expanded) =>
    set((state) => ({
      threadChangedFilesExpandedById: {
        ...state.threadChangedFilesExpandedById,
        [threadId]: { ...state.threadChangedFilesExpandedById[threadId], [turnId]: expanded },
      },
    })),
  markThreadVisited: (threadId, visitedAt) =>
    set((state) => {
      const nextMs = Date.parse(visitedAt);
      if (!Number.isFinite(nextMs)) return state;
      const prev = state.threadLastVisitedAtById[threadId];
      if (prev && Number.isFinite(Date.parse(prev)) && Date.parse(prev) >= nextMs) return state;
      return {
        threadLastVisitedAtById: { ...state.threadLastVisitedAtById, [threadId]: visitedAt },
      };
    }),
}));

/**
 * Every thread's local visit time, for the thread sidebar list whose rows each read their own entry: it re-renders when any
 * entry changes (useShallow skips only emits that leave every entry as it was).
 */
export function useThreadLastVisitedTimes(): Readonly<Record<string, string>> {
  return useUiStateStore(useShallow((state) => state.threadLastVisitedAtById));
}
