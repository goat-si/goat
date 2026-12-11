import {
  AuthFilesystemReadScope,
  WS_METHODS,
  sessionGrantsScope,
  type SessionGrantInput,
} from "@goat2/contracts";
import { Atom } from "effect/reactivity";

import type { EnvironmentConnectionPresentation } from "../connection/presentation.ts";
import type { EnvironmentRegistry } from "../connection/registry.ts";
import {
  canNavigateUp,
  getBrowseDirectoryPath,
  getBrowseLeafPathSegment,
  getBrowseParentPath,
  hasTrailingPathSeparator,
  isFilesystemBrowseQuery,
} from "./projects.ts";
import { createEnvironmentRpcQueryAtomFamily } from "./runtime.ts";

const BROWSE_IDLE_TTL_MS = 5_000;

export function resolveFilesystemReadAccess(input: {
  readonly isCatalogReady: boolean;
  readonly connection: Pick<EnvironmentConnectionPresentation, "phase" | "error"> | null;
  readonly session: SessionGrantInput | null;
  readonly sessionError: string | null;
}) {
  if (input.sessionError !== null) {
    return { canReadFiles: false, isPending: false, error: input.sessionError };
  }
  if (input.session === null) {
    // Wait for the catalog before interpreting a missing presentation as offline.
    // Once ready, an offline environment cannot finish its session check.
    const isPending =
      !input.isCatalogReady ||
      input.connection?.phase === "connected" ||
      input.connection?.phase === "connecting" ||
      input.connection?.phase === "reconnecting";
    return {
      canReadFiles: false,
      isPending,
      error: isPending ? null : (input.connection?.error ?? "This environment is not connected."),
    };
  }
  return {
    canReadFiles: sessionGrantsScope(input.session, AuthFilesystemReadScope),
    isPending: false,
    error: null,
  };
}

export function getFilesystemBrowsePath(query: string, platform = "", enabled = true) {
  const isBrowsing = enabled && isFilesystemBrowseQuery(query, platform);
  // A bare drive has no separator, so it would otherwise filter its own listing by "D:".
  const browseQuery = /^[a-zA-Z]:$/.test(query) ? `${query}\\` : query;
  const directoryPath = isBrowsing ? getBrowseDirectoryPath(browseQuery) : "";
  const filterQuery =
    isBrowsing && !hasTrailingPathSeparator(browseQuery)
      ? getBrowseLeafPathSegment(browseQuery)
      : "";
  const parentPath = isBrowsing ? getBrowseParentPath(directoryPath) : null;

  return {
    isBrowsing,
    directoryPath,
    filterQuery,
    parentPath,
    canBrowseUp: isBrowsing && canNavigateUp(directoryPath),
  };
}

// The browse helpers moved to @goat2/client (Cut 2B): the web seam imports them from there; v1 callers keep this path.
export {
  createBrowseNavigationCoordinator,
  filterFilesystemBrowseEntries,
  getFilesystemBrowseTabCompletion,
} from "@goat2/client/filesystem-browse";
export { canPreloadBrowsePath } from "@goat2/client/connection-phase";

export function createFilesystemEnvironmentAtoms<R, E>(
  runtime: Atom.AtomRuntime<EnvironmentRegistry | R, E>,
) {
  return {
    getMetadata: createEnvironmentRpcQueryAtomFamily(runtime, {
      label: "environment-data:filesystem:get-metadata",
      tag: WS_METHODS.filesystemGetMetadata,
    }),
    browse: createEnvironmentRpcQueryAtomFamily(runtime, {
      label: "environment-data:filesystem:browse",
      tag: WS_METHODS.filesystemBrowse,
      // A listing mirrors a directory that can change outside the app, so reopening a picker
      // lists it again. The short TTL only keeps the old listing on screen while it refreshes.
      idleTtlMs: BROWSE_IDLE_TTL_MS,
      staleTimeMs: 0,
    }),
  };
}
