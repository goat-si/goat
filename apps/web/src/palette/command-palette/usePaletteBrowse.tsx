// GOAT 2: split out of components/CommandPalette.tsx (the adapted v1 lift), code moved unchanged.
import { scopedThreadKey, scopeThreadRef } from "@goat2/client/scoped-refs";
import { canPreloadBrowsePath } from "@goat2/client/connection-phase";
import { filterFilesystemBrowseEntries } from "@goat2/client/filesystem-browse";
import { AuthFilesystemReadScope, type EnvironmentId, type FilesystemBrowseEntry } from "@goat2/contracts";
import { useEffect } from "react";
import { filesystemEnvironment, useFilesystemReadAccess } from "../../state/filesystem";
import { useEnvironmentQuery } from "../../state/query";
import { useCommandPaletteDeleteBranchItem } from "../branchDelete";
import { readEnvironmentScope } from "../../state/session";
import { isExplicitRelativeProjectPath } from "../../lib/projectPaths";
import { isWindowsPlatform } from "../../lib/utils";
import {
  resolveCommandPaletteProject,
  filterPinnedBrowseEntries,
} from "../../components/CommandPalette.logic";
import {
  EMPTY_BROWSE_ENTRIES,
  useProjectLookups,
} from "../../components/CommandPaletteLookups";
import { useCommandPaletteThreadActions } from "../../components/CommandPaletteThreadActions";
import type { PaletteSessionBag } from "./usePaletteSession";
import type { PaletteAddProjectStateBag } from "./usePaletteAddProjectState";
import "../../i18n/groups/palette.ts";
import { useWebT } from "../../i18n/index.ts";

/** Current project, thread actions and the folder browse query. */
type PaletteBrowseInput = Pick<
  PaletteSessionBag & PaletteAddProjectStateBag,
  | "activeDraftThread"
  | "activeThread"
  | "browseEnvironmentId"
  | "browseEnvironmentPlatform"
  | "browseNavigation"
  | "browsePath"
  | "currentView"
  | "dispatchSearch"
  | "environments"
  | "isBrowsing"
  | "loadBrowsePath"
  | "pinnedCloneDirectoryName"
  | "props"
  | "query"
  | "scratchEnvironmentId"
  | "setOpen"
>;

export function usePaletteBrowse(ctx: PaletteBrowseInput) {
  const t = useWebT();
  const {
    activeDraftThread,
    activeThread,
    browseEnvironmentId,
    browseEnvironmentPlatform,
    browseNavigation,
    browsePath,
    currentView,
    dispatchSearch,
    environments,
    isBrowsing,
    loadBrowsePath,
    pinnedCloneDirectoryName,
    props,
    query,
    scratchEnvironmentId,
    setOpen,
  } = ctx;
  const { projectByKey } = useProjectLookups();
  const activeThreadKey = activeThread
    ? scopedThreadKey(scopeThreadRef(activeThread.environmentId, activeThread.id))
    : null;
  const supportsThreadFind =
    environments.find((environment) => environment.environmentId === activeThread?.environmentId)
      ?.serverConfig?.threadFind === true;
  const currentProjectEnvironmentId =
    activeThread?.environmentId ?? activeDraftThread?.environmentId ?? null;
  const currentProjectId = activeThread?.projectId ?? activeDraftThread?.projectId ?? null;
  const scratchTargetEnvironmentId = scratchEnvironmentId(currentProjectEnvironmentId);
  const currentProject = resolveCommandPaletteProject(
    projectByKey,
    currentProjectEnvironmentId,
    currentProjectId,
  );
  const currentProjectCwd = currentProject?.workspaceRoot ?? null;
  const currentThreadActionItems = useCommandPaletteThreadActions({
    threadRef: activeThread ? scopeThreadRef(activeThread.environmentId, activeThread.id) : null,
    projectCwd: currentProjectCwd,
  });
  const deleteBranchItem = useCommandPaletteDeleteBranchItem({
    open: props.open,
    cwd: currentProjectCwd,
    threadId: activeThread?.id ?? null,
    isInDeleteBranchSubmenu: currentView?.groups[0]?.value === "git-delete-branch",
    onClose: () => setOpen(false),
    onEnterDeleteBranchSubmenu: (view) => dispatchSearch({ type: "push", view }),
  });
  const currentProjectCwdForBrowse =
    browseEnvironmentId && currentProjectEnvironmentId === browseEnvironmentId
      ? currentProjectCwd
      : null;
  const getBrowseCwdForEnvironment = (environmentId: EnvironmentId | null): string | null =>
    environmentId && currentProjectEnvironmentId === environmentId ? currentProjectCwd : null;
  const relativePathNeedsActiveProject =
    isExplicitRelativeProjectPath(query.trim()) && currentProjectCwdForBrowse === null;
  const browseAccess = useFilesystemReadAccess(browseEnvironmentId);
  const hasBrowseTarget =
    isBrowsing &&
    browsePath.directoryPath.length > 0 &&
    browseEnvironmentId !== null &&
    !relativePathNeedsActiveProject;
  const browseQuery = useEnvironmentQuery(
    browseAccess.canReadFiles && hasBrowseTarget
      ? filesystemEnvironment.browse({
          environmentId: browseEnvironmentId,
          input: {
            partialPath: browsePath.directoryPath,
            ...(currentProjectCwdForBrowse ? { cwd: currentProjectCwdForBrowse } : {}),
          },
        })
      : null,
  );
  const browseResult = browseQuery.data;
  const isBrowsePending = hasBrowseTarget && (browseAccess.isPending || browseQuery.isPending);
  const browseAccessError =
    hasBrowseTarget && !browseAccess.isPending && !browseAccess.canReadFiles
      ? (browseAccess.error ?? t("palette.browseUnavailable"))
      : null;
  const browseEntries = browseResult?.entries ?? EMPTY_BROWSE_ENTRIES;
  const { visibleEntries: visibleBrowseEntries, exactEntry: exactBrowseEntry } =
    pinnedCloneDirectoryName
      ? filterPinnedBrowseEntries({
          browseEntries,
          filterQuery: browsePath.filterQuery,
          pinnedDirectoryName: pinnedCloneDirectoryName,
          caseSensitive: !isWindowsPlatform(browseEnvironmentPlatform),
        })
      : filterFilesystemBrowseEntries<FilesystemBrowseEntry>(browseEntries, browsePath.filterQuery);
  const prefetchBrowsePath = async (
    partialPath: string,
    environmentId: EnvironmentId | null = browseEnvironmentId,
    cwd: string | null = currentProjectCwdForBrowse,
  ): Promise<void> => {
    if (!environmentId) {
      return;
    }
    const environment = environments.find((candidate) => candidate.environmentId === environmentId);
    if (
      !readEnvironmentScope(environmentId, AuthFilesystemReadScope) ||
      !canPreloadBrowsePath(environment?.connection.phase)
    ) {
      return;
    }
    await loadBrowsePath({
      environmentId,
      input: {
        partialPath,
        ...(cwd ? { cwd } : {}),
      },
    });
  };
  // ratchet-allow react-effect-hooks -- GOAT 1's unmount cleanup, moved from CommandPalette.tsx: a closing palette drops its pending folder navigation.
  useEffect(
    () => () => {
      browseNavigation.invalidate();
    },
    [browseNavigation],
  );
  return {
    activeThreadKey,
    browseAccessError,
    browseResult,
    currentProject,
    currentProjectCwdForBrowse,
    currentProjectId,
    currentThreadActionItems,
    deleteBranchItem,
    exactBrowseEntry,
    getBrowseCwdForEnvironment,
    isBrowsePending,
    prefetchBrowsePath,
    projectByKey,
    relativePathNeedsActiveProject,
    scratchTargetEnvironmentId,
    supportsThreadFind,
    visibleBrowseEntries,
  };
}

export type PaletteBrowseBag = ReturnType<typeof usePaletteBrowse>;
