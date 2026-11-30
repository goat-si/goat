// GOAT 2 port of packages/client-runtime/src/state/filesystem.ts @ 916b5ccc1b2.
import type { FilesystemBrowseEntry } from "@goat/contracts";
import type { EnvironmentConnectionPhase } from "../connection/index";
import {
  filterFilesystemBrowseEntries as filterEntries,
  getFilesystemBrowseTabCompletion as tabCompletion,
} from "../../../../goat2/palette/browse";
import {
  canNavigateUp,
  getBrowseDirectoryPath,
  getBrowseLeafPathSegment,
  getBrowseParentPath,
  hasTrailingPathSeparator,
  isFilesystemBrowseQuery,
} from "./projects";

export function getFilesystemBrowsePath(query: string, platform = "", enabled = true) {
  const isBrowsing = enabled && isFilesystemBrowseQuery(query, platform);
  const browseQuery = /^[a-zA-Z]:$/.test(query) ? `${query}\\` : query;
  const directoryPath = isBrowsing ? getBrowseDirectoryPath(browseQuery) : "";
  const filterQuery =
    isBrowsing && !hasTrailingPathSeparator(browseQuery) ? getBrowseLeafPathSegment(browseQuery) : "";
  const parentPath = isBrowsing ? getBrowseParentPath(directoryPath) : null;
  return { isBrowsing, directoryPath, filterQuery, parentPath, canBrowseUp: isBrowsing && canNavigateUp(directoryPath) };
}

export function filterFilesystemBrowseEntries(
  entries: ReadonlyArray<FilesystemBrowseEntry>,
  query: string,
) {
  return filterEntries(entries, query);
}

export function getFilesystemBrowseTabCompletion(
  visibleEntries: ReadonlyArray<FilesystemBrowseEntry>,
  filterQuery: string,
) {
  return tabCompletion(visibleEntries, filterQuery);
}

export function createBrowseNavigationCoordinator() {
  let generation = 0;

  return {
    invalidate: () => {
      generation += 1;
    },
    run: async (load: () => Promise<void>, commit: () => void) => {
      const navigationGeneration = ++generation;
      await load();
      if (navigationGeneration !== generation) {
        return false;
      }
      commit();
      return true;
    },
  };
}

export function canPreloadBrowsePath(
  connectionPhase: EnvironmentConnectionPhase | null | undefined,
): boolean {
  return connectionPhase === "connected";
}
