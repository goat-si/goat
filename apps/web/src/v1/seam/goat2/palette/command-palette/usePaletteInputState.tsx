// GOAT 2: split out of components/CommandPalette.tsx (the adapted v1 lift), code moved unchanged.
import { isElectronRenderer } from "../../../../env";
import { canCreateProjectInEnvironment } from "@goat/client-runtime/operations/projects";
import { AuthOrchestrationOperateScope, AuthSourceControlWriteScope } from "@goat/contracts";
import { useEnvironmentScope } from "../../../../state/session";
import {
  hasTrailingPathSeparator,
  resolveProjectPathForDispatch,
} from "../../../../lib/projectPaths";
import { getLocalFileManagerName, isMacPlatform } from "../../../../lib/utils";
import {
  getCommandPaletteInputPlaceholder,
  remoteProjectInputPlaceholder,
} from "../../../../components/CommandPalette.logic";
import type { PaletteSessionBag } from "./usePaletteSession";
import type { PaletteAddProjectStateBag } from "./usePaletteAddProjectState";
import type { PaletteBrowseBag } from "./usePaletteBrowse";

/** Input placeholder, submit labels and submit availability. */
type PaletteInputStateInput = Pick<
  PaletteSessionBag & PaletteAddProjectStateBag & PaletteBrowseBag,
  | "addProjectCloneFlow"
  | "browseAccessError"
  | "browseDesktopInstanceId"
  | "browseDirectoryPath"
  | "browseEnvironment"
  | "browseEnvironmentId"
  | "browseEnvironmentIsDesktopLocal"
  | "browseResult"
  | "canCreateProject"
  | "currentProjectCwdForBrowse"
  | "exactBrowseEntry"
  | "highlightedItemValue"
  | "isBrowsePending"
  | "isBrowsing"
  | "isRemoteProjectCloning"
  | "isRemoteProjectLookingUp"
  | "m"
  | "newProjectFlow"
  | "paletteMode"
  | "primaryEnvironmentId"
  | "query"
  | "relativePathNeedsActiveProject"
>;

export function usePaletteInputState(ctx: PaletteInputStateInput) {
  const {
    addProjectCloneFlow,
    browseAccessError,
    browseDesktopInstanceId,
    browseDirectoryPath,
    browseEnvironment,
    browseEnvironmentId,
    browseEnvironmentIsDesktopLocal,
    browseResult,
    canCreateProject,
    currentProjectCwdForBrowse,
    exactBrowseEntry,
    highlightedItemValue,
    isBrowsePending,
    isBrowsing,
    isRemoteProjectCloning,
    isRemoteProjectLookingUp,
    m,
    newProjectFlow,
    paletteMode,
    primaryEnvironmentId,
    query,
    relativePathNeedsActiveProject,
  } = ctx;
  const inputPlaceholder =
    newProjectFlow !== null
      ? "Project name"
      : (remoteProjectInputPlaceholder(addProjectCloneFlow) ??
        m(getCommandPaletteInputPlaceholder(paletteMode)));
  const isSubmenu = paletteMode === "submenu" || paletteMode === "submenu-browse";
  const hasHighlightedBrowseItem = highlightedItemValue?.startsWith("browse:") ?? false;
  const canWriteSourceControl = useEnvironmentScope(
    addProjectCloneFlow?.environmentId ?? null,
    AuthSourceControlWriteScope,
  );
  const canCreateClonedProject = useEnvironmentScope(
    addProjectCloneFlow?.environmentId ?? null,
    AuthOrchestrationOperateScope,
  );
  const canCloneProject = canWriteSourceControl && canCreateClonedProject;
  const isCloneDestinationStep = addProjectCloneFlow?.step === "confirm";
  const canSubmitBrowsePath =
    isBrowsing &&
    !relativePathNeedsActiveProject &&
    canCreateProject &&
    (!isCloneDestinationStep || canCloneProject) &&
    canCreateProjectInEnvironment(browseEnvironment?.connection.phase);
  const willCreateProjectPath =
    canSubmitBrowsePath &&
    !isBrowsePending &&
    browseAccessError === null &&
    query.trim().length > 0 &&
    !hasHighlightedBrowseItem &&
    (hasTrailingPathSeparator(query) ? !browseResult : exactBrowseEntry === null);
  const useMetaForMod = isMacPlatform(navigator.platform);
  const submitModifierLabel = useMetaForMod ? "\u2318" : "Ctrl";
  const submitActionLabel = isCloneDestinationStep
    ? willCreateProjectPath
      ? "Create & Clone"
      : "Clone"
    : willCreateProjectPath
      ? "Create & Add"
      : "Add";
  const addShortcutLabel = hasHighlightedBrowseItem ? `${submitModifierLabel} Enter` : "Enter";
  const hasHighlightedNewProjectItem = newProjectFlow !== null && highlightedItemValue !== null;
  const createShortcutLabel = hasHighlightedNewProjectItem
    ? `${submitModifierLabel} Enter`
    : "Enter";
  const remoteProjectButtonLabel = addProjectCloneFlow
    ? addProjectCloneFlow.source === "url"
      ? "Continue"
      : "Lookup"
    : null;
  const isRemoteProjectPending = isRemoteProjectLookingUp || isRemoteProjectCloning;
  const canSubmitRemoteProjectFlow =
    addProjectCloneFlow?.step === "repository" &&
    query.trim().length > 0 &&
    canCreateProjectInEnvironment(browseEnvironment?.connection.phase) &&
    !isRemoteProjectPending;
  const fileManagerName = getLocalFileManagerName(navigator.platform);
  const canOpenProjectFromFileManager =
    isBrowsing &&
    browseEnvironmentId !== null &&
    (browseEnvironmentId === primaryEnvironmentId ||
      (browseEnvironmentIsDesktopLocal && browseDesktopInstanceId !== null)) &&
    isElectronRenderer();
  const fileManagerInitialPath = (() => {
    if (!canOpenProjectFromFileManager) {
      return undefined;
    }

    const trimmedQuery = query.trim();
    if (trimmedQuery.length === 0) {
      return undefined;
    }

    const initialPath = hasTrailingPathSeparator(query)
      ? (browseResult?.parentPath ?? trimmedQuery)
      : browseDirectoryPath || trimmedQuery;

    const resolvedPath = resolveProjectPathForDispatch(initialPath, currentProjectCwdForBrowse);
    return resolvedPath.length > 0 ? resolvedPath : undefined;
  })();
  return {
    addShortcutLabel,
    canCloneProject,
    canOpenProjectFromFileManager,
    canSubmitBrowsePath,
    canSubmitRemoteProjectFlow,
    createShortcutLabel,
    fileManagerInitialPath,
    fileManagerName,
    hasHighlightedBrowseItem,
    hasHighlightedNewProjectItem,
    inputPlaceholder,
    isCloneDestinationStep,
    isRemoteProjectPending,
    isSubmenu,
    remoteProjectButtonLabel,
    submitActionLabel,
    useMetaForMod,
    willCreateProjectPath,
  };
}

export type PaletteInputStateBag = ReturnType<typeof usePaletteInputState>;
