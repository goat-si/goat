// GOAT 2: split out of components/CommandPalette.tsx (the adapted v1 lift), code moved unchanged.
import { getCloneDirectoryLeafName, getAddProjectInitialQuery } from "@goat2/client-runtime/operations/projects";
import { canCreateProjectInEnvironment } from "@goat2/client/connection-phase";
import { connectionStatusText } from "../../../packages/client-runtime/src/connection/index.ts";
import { getFilesystemBrowsePath } from "../../../packages/client-runtime/src/state/filesystem.ts";
import { createBrowseNavigationCoordinator } from "@goat2/client/filesystem-browse";
import {
  AuthOrchestrationOperateScope,
  type EnvironmentId,
  SourceControlProviderKind,
  resolveEnvironmentMachineKind,
} from "@goat2/contracts";
import { useRef, useState } from "react";
import {
  desktopLocalBackendId,
  isDesktopLocalConnectionTarget,
} from "../../../../connection/desktopLocal";
import { useEnvironmentQuery } from "../../../../state/query";
import { useEnvironmentScope } from "../../../../state/session";
import { sourceControlEnvironment } from "../../../../state/sourceControl";
import { useNewProject } from "../../../../hooks/useNewProject";
import { useProjectPin } from "../../../../hooks/useProjectGroupUpdate";
import { resolveThreadActionProjectRef } from "../../../../lib/chatThreadActions";
import {
  type CommandPaletteActionItem,
  type CommandPaletteProject,
  getCommandPaletteMode,
  type AddProjectCloneFlow,
  type AddProjectEnvironmentOption,
  getEnvironmentBrowsePlatform,
} from "../../../../components/CommandPalette.logic";
import { resolveEnvironmentOptionLabel } from "../../../../components/BranchToolbar.logic";
import {
  useEnvironmentLookups,
  useSortedProjectGroups,
} from "../../../../components/CommandPaletteLookups";
import { pickableProjectGroups } from "@goat2/client-runtime/state/project-grouping";
import { buildSidebarProjectPickerEntries } from "../../../../sidebarProjectGrouping";
import type { PaletteSessionBag } from "./usePaletteSession";

/** Add-project flow state, project picker entries, machine options and the browse target. */
type PaletteAddProjectStateInput = Pick<
  PaletteSessionBag,
  | "activeDraftThread"
  | "activeThread"
  | "currentView"
  | "defaultProjectRef"
  | "desktopLocalBootstraps"
  | "environments"
  | "handleNewThread"
  | "query"
>;

export function usePaletteAddProjectState(ctx: PaletteAddProjectStateInput) {
  const {
    activeDraftThread,
    activeThread,
    currentView,
    defaultProjectRef,
    desktopLocalBootstraps,
    environments,
    handleNewThread,
    query,
  } = ctx;
  const [browseGeneration, setBrowseGeneration] = useState(0);
  const [browseNavigation] = useState(createBrowseNavigationCoordinator);
  const [addProjectEnvironmentId, setAddProjectEnvironmentId] = useState<EnvironmentId | null>(
    null,
  );
  const [isPickingProjectFolder, setIsPickingProjectFolder] = useState(false);
  const [addProjectCloneFlow, setAddProjectCloneFlow] = useState<AddProjectCloneFlow | null>(null);
  const [newProjectFlow, setNewProjectFlow] = useState<{
    readonly environmentId: EnvironmentId;
    readonly sourcesEnvironmentId: EnvironmentId | null;
  } | null>(null);
  const [newProjectPublishes, setNewProjectPublishes] = useState(false);
  const [newProjectPublishKind, setNewProjectPublishKind] =
    useState<SourceControlProviderKind | null>(null);
  const [isCreatingNewProject, setIsCreatingNewProject] = useState(false);
  // State lags a render behind, so a repeated Enter could start a second create.
  const newProjectSubmittingRef = useRef(false);
  const createNewProject = useNewProject();
  const cloneLookupGeneration = useRef(0);
  const [isRemoteProjectLookingUp, setIsRemoteProjectLookingUp] = useState(false);
  const [isRemoteProjectCloning, setIsRemoteProjectCloning] = useState(false);
  const { environmentLabelById, projectEnvironmentLocationById } = useEnvironmentLookups();
  const projectGroups = useSortedProjectGroups(environmentLabelById);
  const contextualProjectRef = resolveThreadActionProjectRef({
    activeDraftThread,
    activeThread: activeThread ?? undefined,
    defaultProjectRef,
    handleNewThread,
  });
  const projectPickerEntries = buildSidebarProjectPickerEntries({
    groups: pickableProjectGroups(projectGroups),
    preferredProjectRef: contextualProjectRef,
  });
  const pickerProjects = projectPickerEntries.map(({ group, targetProject }) => ({
    ...targetProject,
    displayName: group.displayName,
  }));
  const projectGroupByTargetKey = new Map(
    projectPickerEntries.map(({ group, targetProject }) => [
      `${targetProject.environmentId}:${targetProject.id}`,
      group,
    ]),
  );
  const { canPinProjectGroup, toggleProjectGroupPin } = useProjectPin();
  // A row's target record can change when another machine's copy loads, so the kept
  // order follows the project group instead.
  const rowOrderKey = (prefix: string) => (item: CommandPaletteActionItem) =>
    projectGroupByTargetKey.get(item.value.slice(prefix.length + 1))?.projectKey ?? item.value;
  const projectPin = (project: CommandPaletteProject) => {
    const group = projectGroupByTargetKey.get(`${project.environmentId}:${project.id}`);
    return group && canPinProjectGroup(group)
      ? {
          name: group.displayName,
          pinned: group.pinned,
          toggle: () => toggleProjectGroupPin(group),
        }
      : null;
  };
  const addProjectEnvironmentOptions = (() => {
    const options = environments
      .filter((environment) => canCreateProjectInEnvironment(environment.connection.phase))
      .map((environment): AddProjectEnvironmentOption => {
        const isPrimary = environment.entry.target._tag === "PrimaryConnectionTarget";
        return {
          environmentId: environment.environmentId,
          label: resolveEnvironmentOptionLabel({
            isPrimary,
            environmentId: environment.environmentId,
            runtimeLabel: environment.label,
          }),
          isPrimary,
          machine: resolveEnvironmentMachineKind(environment.serverConfig),
          isConnected: canCreateProjectInEnvironment(environment.connection.phase),
          status: connectionStatusText(environment.connection),
        };
      });
    options.sort((left, right) => {
      if (left.isPrimary !== right.isPrimary) {
        return left.isPrimary ? -1 : 1;
      }
      return left.label.localeCompare(right.label);
    });
    return options;
  })();
  const defaultAddProjectEnvironmentId =
    addProjectEnvironmentOptions.find((option) => option.isConnected)?.environmentId ?? null;
  const wslAddProjectEnvironmentOption =
    addProjectEnvironmentOptions.find((option) => {
      if (!option.isConnected) {
        return false;
      }
      const environment = environments.find(
        (candidate) => candidate.environmentId === option.environmentId,
      );
      return environment
        ? desktopLocalBackendId(environment.entry.target)?.startsWith("wsl:") === true
        : false;
    }) ?? null;
  const browseEnvironmentId = addProjectEnvironmentId ?? defaultAddProjectEnvironmentId;
  const canCreateProject = useEnvironmentScope(browseEnvironmentId, AuthOrchestrationOperateScope);
  const browseEnvironment =
    environments.find((environment) => environment.environmentId === browseEnvironmentId) ?? null;
  const browseEnvironmentIsDesktopLocal =
    browseEnvironment !== null && isDesktopLocalConnectionTarget(browseEnvironment.entry.target);
  // pickFolder routes desktop-local environments by pool id, not catalog environmentId.
  const browseDesktopInstanceId = (() => {
    if (!browseEnvironmentIsDesktopLocal || browseEnvironment === null) {
      return null;
    }
    const displayUrl = browseEnvironment.displayUrl;
    if (displayUrl === null) {
      return null;
    }
    return (
      desktopLocalBootstraps.find((bootstrap) => bootstrap.httpBaseUrl === displayUrl)?.id ?? null
    );
  })();
  const sourceControlDiscovery = useEnvironmentQuery(
    browseEnvironmentId === null
      ? null
      : sourceControlEnvironment.discovery({
          environmentId: browseEnvironmentId,
          input: {},
        }),
  );
  const browseEnvironmentPlatform = getEnvironmentBrowsePlatform(
    browseEnvironment?.serverConfig?.environment.platform.os,
  );
  const isRemoteProjectCloneFlow = addProjectCloneFlow !== null;
  const isRemoteProjectRepositoryStep = addProjectCloneFlow?.step === "repository";
  const pinnedCloneDirectoryName =
    addProjectCloneFlow?.step === "confirm"
      ? getCloneDirectoryLeafName(
          addProjectCloneFlow.remoteUrl,
          environments.find(
            (candidate) => candidate.environmentId === addProjectCloneFlow.environmentId,
          )?.serverConfig?.settings.ghqCloneLayout === true,
          addProjectCloneFlow.repository?.nameWithOwner ?? addProjectCloneFlow.remoteUrl,
        )
      : "";
  const canBrowsePaths =
    browseEnvironmentId !== null && !isRemoteProjectRepositoryStep && newProjectFlow === null;
  const browsePath = getFilesystemBrowsePath(query, browseEnvironmentPlatform, canBrowsePaths);
  const isBrowsing = browsePath.isBrowsing;
  const browseDirectoryPath = browsePath.directoryPath;
  const paletteMode = getCommandPaletteMode({ currentView, isBrowsing });
  const getAddProjectInitialQueryForEnvironment = (environmentId: EnvironmentId | null): string => {
    const environment = environments.find((candidate) => candidate.environmentId === environmentId);
    return getAddProjectInitialQuery(environment?.serverConfig?.settings.addProjectBaseDirectory);
  };
  return {
    addProjectCloneFlow,
    addProjectEnvironmentId,
    addProjectEnvironmentOptions,
    browseDesktopInstanceId,
    browseDirectoryPath,
    browseEnvironment,
    browseEnvironmentId,
    browseEnvironmentIsDesktopLocal,
    browseEnvironmentPlatform,
    browseGeneration,
    browseNavigation,
    browsePath,
    canBrowsePaths,
    canCreateProject,
    canPinProjectGroup,
    cloneLookupGeneration,
    contextualProjectRef,
    createNewProject,
    defaultAddProjectEnvironmentId,
    environmentLabelById,
    getAddProjectInitialQueryForEnvironment,
    isBrowsing,
    isCreatingNewProject,
    isPickingProjectFolder,
    isRemoteProjectCloneFlow,
    isRemoteProjectCloning,
    isRemoteProjectLookingUp,
    newProjectFlow,
    newProjectPublishKind,
    newProjectPublishes,
    newProjectSubmittingRef,
    paletteMode,
    pickerProjects,
    pinnedCloneDirectoryName,
    projectEnvironmentLocationById,
    projectGroupByTargetKey,
    projectGroups,
    projectPickerEntries,
    projectPin,
    rowOrderKey,
    setAddProjectCloneFlow,
    setAddProjectEnvironmentId,
    setBrowseGeneration,
    setIsCreatingNewProject,
    setIsPickingProjectFolder,
    setIsRemoteProjectCloning,
    setIsRemoteProjectLookingUp,
    setNewProjectFlow,
    setNewProjectPublishKind,
    setNewProjectPublishes,
    sourceControlDiscovery,
    toggleProjectGroupPin,
    wslAddProjectEnvironmentOption,
  };
}

export type PaletteAddProjectStateBag = ReturnType<typeof usePaletteAddProjectState>;
