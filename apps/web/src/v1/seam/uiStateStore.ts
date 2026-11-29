// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/uiStateStore.ts @916b5cc. Only the changed-files expansion the lifted rows read, and (wp8) the last-visited times the thread sidebar rows read (filled from GOAT 2's read marks by the sidebar seam); kept in memory (GOAT 2 ui-state is apps/web/src/ui-state).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { create } from "zustand";

interface Goat2UiStateStore {
  readonly threadLastVisitedAtById: Readonly<Record<string, string>>;
  readonly threadChangedFilesExpandedById: Readonly<Record<string, Readonly<Record<string, boolean>>>>;
  readonly setThreadChangedFilesExpanded: (threadId: string, turnId: string, expanded: boolean) => void;
}

export const useUiStateStore = create<Goat2UiStateStore>((set) => ({
  threadLastVisitedAtById: {},
  threadChangedFilesExpandedById: {},
  setThreadChangedFilesExpanded: (threadId, turnId, expanded) =>
    set((state) => ({
      threadChangedFilesExpandedById: {
        ...state.threadChangedFilesExpandedById,
        [threadId]: { ...state.threadChangedFilesExpandedById[threadId], [turnId]: expanded },
      },
    })),
}));
