// Per-thread frontier file-finder filter state and pure matching helpers for the Changes tab (U-24).
import { classifyChangedFile, isTestChangedFile } from "@goat2/client/changed-file-kind";
import { create } from "zustand";

export type ChangesStatusFilter = "all" | "added" | "modified" | "deleted";

export type NormalizedChangeStatus = Exclude<ChangesStatusFilter, "all">;

export interface ChangesFilterState {
  readonly query: string;
  readonly status: ChangesStatusFilter;
  readonly hideTests: boolean;
  readonly hideGenerated: boolean;
}

export interface ChangesFilterableFile {
  readonly path: string;
  readonly previousPath?: string | null | undefined;
  readonly changeType?: string | null | undefined;
}

export interface ChangesStatusCounts {
  readonly all: number;
  readonly added: number;
  readonly modified: number;
  readonly deleted: number;
}

export const DEFAULT_CHANGES_FILTER: ChangesFilterState = {
  query: "",
  status: "all",
  hideTests: false,
  hideGenerated: false,
};

export function normalizeChangeStatus(changeType?: string | null): NormalizedChangeStatus {
  const normalized = changeType?.trim().toLowerCase() ?? "";
  if (normalized === "new" || normalized === "added") return "added";
  if (normalized === "deleted") return "deleted";
  return "modified";
}

export function isTestDiffPath(path: string): boolean {
  return isTestChangedFile(path);
}

export function isGeneratedDiffPath(path: string): boolean {
  return classifyChangedFile(path) === "generated";
}

export function hasActiveChangesFilter(filter: ChangesFilterState): boolean {
  return (
    filter.query.trim().length > 0 ||
    filter.status !== "all" ||
    filter.hideTests ||
    filter.hideGenerated
  );
}

export function matchesChangesFilter(
  file: ChangesFilterableFile,
  filter: ChangesFilterState,
): boolean {
  if (filter.status !== "all" && normalizeChangeStatus(file.changeType) !== filter.status) {
    return false;
  }
  if (filter.hideTests && isTestDiffPath(file.path)) {
    return false;
  }
  if (filter.hideGenerated && isGeneratedDiffPath(file.path)) {
    return false;
  }
  const query = filter.query.trim().toLowerCase();
  if (query.length > 0) {
    const pathMatches = file.path.toLowerCase().includes(query);
    const previousMatches =
      typeof file.previousPath === "string" && file.previousPath.toLowerCase().includes(query);
    if (!pathMatches && !previousMatches) return false;
  }
  return true;
}

export function filterChangeFiles<T extends ChangesFilterableFile>(
  files: readonly T[],
  filter: ChangesFilterState,
): T[] {
  if (!hasActiveChangesFilter(filter)) return [...files];
  return files.filter((file) => matchesChangesFilter(file, filter));
}

export function countChangesByStatus(
  files: readonly { readonly changeType?: string | null | undefined }[],
): ChangesStatusCounts {
  let added = 0;
  let modified = 0;
  let deleted = 0;
  for (const file of files) {
    const status = normalizeChangeStatus(file.changeType);
    if (status === "added") added += 1;
    else if (status === "deleted") deleted += 1;
    else modified += 1;
  }
  return { all: files.length, added, modified, deleted };
}

export function selectChangesFilter(
  byThreadId: Readonly<Record<string, ChangesFilterState>>,
  threadId: string,
): ChangesFilterState {
  return byThreadId[threadId] ?? DEFAULT_CHANGES_FILTER;
}

export interface ChangesFilterStoreState {
  readonly byThreadId: Readonly<Record<string, ChangesFilterState>>;
  setQuery: (threadId: string, query: string) => void;
  setStatus: (threadId: string, status: ChangesStatusFilter) => void;
  toggleHideTests: (threadId: string) => void;
  toggleHideGenerated: (threadId: string) => void;
  resetFilter: (threadId: string) => void;
  clearThread: (threadId: string) => void;
}

function isExactDefaultFilter(filter: ChangesFilterState): boolean {
  return (
    filter.query === "" &&
    filter.status === "all" &&
    !filter.hideTests &&
    !filter.hideGenerated
  );
}

function filtersEqual(left: ChangesFilterState, right: ChangesFilterState): boolean {
  return (
    left.query === right.query &&
    left.status === right.status &&
    left.hideTests === right.hideTests &&
    left.hideGenerated === right.hideGenerated
  );
}

function updateThreadFilter(
  state: ChangesFilterStoreState,
  threadId: string,
  updater: (current: ChangesFilterState) => ChangesFilterState,
): ChangesFilterStoreState | Partial<ChangesFilterStoreState> {
  const current = selectChangesFilter(state.byThreadId, threadId);
  const next = updater(current);
  if (filtersEqual(current, next)) return state;
  if (isExactDefaultFilter(next)) {
    if (!(threadId in state.byThreadId)) return state;
    const { [threadId]: _removed, ...rest } = state.byThreadId;
    return { byThreadId: rest };
  }
  return {
    byThreadId: {
      ...state.byThreadId,
      [threadId]: next,
    },
  };
}

function removeThreadFilter(
  state: ChangesFilterStoreState,
  threadId: string,
): ChangesFilterStoreState | Partial<ChangesFilterStoreState> {
  if (!(threadId in state.byThreadId)) return state;
  const { [threadId]: _removed, ...rest } = state.byThreadId;
  return { byThreadId: rest };
}

export const useChangesFilterStore = create<ChangesFilterStoreState>()((set) => ({
  byThreadId: {},
  setQuery: (threadId, query) =>
    set((state) => updateThreadFilter(state, threadId, (current) => ({ ...current, query }))),
  setStatus: (threadId, status) =>
    set((state) => updateThreadFilter(state, threadId, (current) => ({ ...current, status }))),
  toggleHideTests: (threadId) =>
    set((state) =>
      updateThreadFilter(state, threadId, (current) => ({
        ...current,
        hideTests: !current.hideTests,
      })),
    ),
  toggleHideGenerated: (threadId) =>
    set((state) =>
      updateThreadFilter(state, threadId, (current) => ({
        ...current,
        hideGenerated: !current.hideGenerated,
      })),
    ),
  resetFilter: (threadId) => set((state) => removeThreadFilter(state, threadId)),
  clearThread: (threadId) => set((state) => removeThreadFilter(state, threadId)),
}));
