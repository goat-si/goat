// GOAT 2 port of packages/client-runtime/src/state/filesystem.ts @ 916b5ccc1b2.
import type { FilesystemBrowseEntry } from "@goat2/contracts";
import {
  filterFilesystemBrowseEntries as filterEntries,
  getFilesystemBrowseTabCompletion as tabCompletion,
} from "@goat2/client/filesystem-browse";
import {
  canNavigateUp,
  getBrowseDirectoryPath,
  getBrowseLeafPathSegment,
  getBrowseParentPath,
  hasTrailingPathSeparator,
  isFilesystemBrowseQuery,
} from "../../../../../../../../../packages/client-runtime/src/state/projectPaths.ts";

export function getFilesystemBrowsePath(query: string, platform = "", enabled = true) {
  const isBrowsing = enabled && isFilesystemBrowseQuery(query, platform);
  const browseQuery = /^[a-zA-Z]:$/.test(query) ? `${query}\\` : query;
  const directoryPath = isBrowsing ? getBrowseDirectoryPath(browseQuery) : "";
  const filterQuery =
    isBrowsing && !hasTrailingPathSeparator(browseQuery) ? getBrowseLeafPathSegment(browseQuery) : "";
  const parentPath = isBrowsing ? getBrowseParentPath(directoryPath) : null;
  return { isBrowsing, directoryPath, filterQuery, parentPath, canBrowseUp: isBrowsing && canNavigateUp(directoryPath) };
}

// The browse helpers live in @goat2/client (Cut 2B), one copy for v1, the phone and this port. The lifted palette types
// its results as ReturnType<typeof filterFilesystemBrowseEntries>, so these keep v1's entry type.
export { createBrowseNavigationCoordinator } from "@goat2/client/filesystem-browse";
export { canPreloadBrowsePath } from "@goat2/client/connection-phase";

export function filterFilesystemBrowseEntries(entries: ReadonlyArray<FilesystemBrowseEntry>, query: string) {
  return filterEntries(entries, query);
}

export function getFilesystemBrowseTabCompletion(visibleEntries: ReadonlyArray<FilesystemBrowseEntry>, filterQuery: string) {
  return tabCompletion(visibleEntries, filterQuery);
}
