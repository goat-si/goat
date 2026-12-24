// GOAT 2: split out of components/CommandPalette.tsx (the adapted v1 lift), code moved unchanged.
import { topLevelThreadCandidates } from "../../components/sidebar/topLevelThreadCandidates";
import { scopeProjectRef, scopeThreadRef } from "@goat2/client/scoped-refs";
import {
  getCloneDestinationPath,
  getCloneDirectoryPath,
  getDefaultCloneUrl,
  getNewProjectPublishTarget,
  getNewProjectPublishTargets,
  githubIncompleteOwnerRepositoryMessage,
  normalizePastedCloneUrl,
  addProjectRemoteSourceProvider,
} from "@goat2/client/runtime/operations/projects";
import { canCreateProjectInEnvironment } from "@goat2/client/connection-phase";
import {
  isAtomCommandInterrupted,
  settlePromise,
  squashAtomCommandFailure,
} from "~/lib/atomCommands.ts";
import {
  AuthOrchestrationOperateScope,
  AuthSourceControlWriteScope,
  type EnvironmentId,
} from "@goat2/contracts";
import { readEnvironmentProxiedByHub, readEnvironmentScope } from "../../state/session";
import { reportProjectFailure } from "../useProjectGroupUpdate";
import {
  findProjectByPath,
  inferProjectTitleFromPath,
  isExplicitRelativeProjectPath,
  isUnsupportedWindowsProjectPath,
  resolveProjectPathForDispatch,
} from "../../lib/projectPaths";
import { getLatestThreadForProject } from "../../lib/threadSort";
import { newProjectId } from "../../lib/utils";
import { buildThreadRouteParams } from "../../threadRoutes";
import { errorMessage } from "../../components/CommandPalette.logic";
import { stackedThreadToast, toastManager } from "../../components/ui/toast";
import type { PaletteSessionBag } from "./usePaletteSession";
import type { PaletteAddProjectStateBag } from "./usePaletteAddProjectState";
import type { PaletteBrowseBag } from "./usePaletteBrowse";
import type { PaletteViewNavigationBag } from "./usePaletteViewNavigation";
import "../../i18n/groups/palette.ts";
import { webT } from "../../i18n/index.ts";

/** Add-project, new-project and clone submit actions. */
type PaletteProjectSubmitInput = Pick<
  PaletteSessionBag & PaletteAddProjectStateBag & PaletteBrowseBag & PaletteViewNavigationBag,
  | "addProjectCloneFlow"
  | "allThreads"
  | "browseEnvironment"
  | "browseEnvironmentId"
  | "browseEnvironmentPlatform"
  | "clientSettings"
  | "cloneLookupGeneration"
  | "cloneRepository"
  | "createNewProject"
  | "createProject"
  | "currentProjectCwdForBrowse"
  | "environments"
  | "getAddProjectInitialQueryForEnvironment"
  | "handleNewThread"
  | "isCreatingNewProject"
  | "isRemoteProjectCloning"
  | "isRemoteProjectLookingUp"
  | "lookupRepository"
  | "navigate"
  | "newProjectFlow"
  | "newProjectPublishKind"
  | "newProjectPublishes"
  | "newProjectSubmittingRef"
  | "offerSettingsFor"
  | "projects"
  | "query"
  | "setAddProjectCloneFlow"
  | "setBrowseGeneration"
  | "setHighlightedItemValue"
  | "setIsCreatingNewProject"
  | "setIsRemoteProjectCloning"
  | "setIsRemoteProjectLookingUp"
  | "setOpen"
  | "setQuery"
  | "sourceControlDiscovery"
  | "startProjectClone"
  | "updateProject"
>;

export function createPaletteProjectSubmit(ctx: PaletteProjectSubmitInput) {
  const {
    addProjectCloneFlow,
    allThreads,
    browseEnvironment,
    browseEnvironmentId,
    browseEnvironmentPlatform,
    clientSettings,
    cloneLookupGeneration,
    cloneRepository,
    createNewProject,
    createProject,
    currentProjectCwdForBrowse,
    environments,
    getAddProjectInitialQueryForEnvironment,
    handleNewThread,
    isCreatingNewProject,
    isRemoteProjectCloning,
    isRemoteProjectLookingUp,
    lookupRepository,
    navigate,
    newProjectFlow,
    newProjectPublishKind,
    newProjectPublishes,
    newProjectSubmittingRef,
    offerSettingsFor,
    projects,
    query,
    setAddProjectCloneFlow,
    setBrowseGeneration,
    setHighlightedItemValue,
    setIsCreatingNewProject,
    setIsRemoteProjectCloning,
    setIsRemoteProjectLookingUp,
    setOpen,
    setQuery,
    sourceControlDiscovery,
    startProjectClone,
    updateProject,
  } = ctx;
  const handleAddProjectForEnvironment = async (input: {
    readonly environmentId: EnvironmentId;
    readonly rawCwd: string;
    readonly platform: string;
    readonly currentProjectCwd: string | null;
  }) => {
    const environment = environments.find(
      (candidate) => candidate.environmentId === input.environmentId,
    );
    if (!canCreateProjectInEnvironment(environment?.connection.phase)) {
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: webT("palette.environmentUnavailable"),
          description: webT("palette.environmentNotConnected", { environment: environment?.label ?? webT("palette.selectedEnvironment") }),
        }),
      );
      return;
    }
    const rawCwd = input.rawCwd;

    if (isUnsupportedWindowsProjectPath(rawCwd.trim(), input.platform)) {
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: webT("settings.projects.add.errAddToastTitle"),
          description: webT("palette.windowsPathsOnly"),
        }),
      );
      return;
    }

    if (isExplicitRelativeProjectPath(rawCwd.trim()) && !input.currentProjectCwd) {
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: webT("settings.projects.add.errAddToastTitle"),
          description: webT("search.palette.relativeNeedsProject"),
        }),
      );
      return;
    }

    const cwd = resolveProjectPathForDispatch(rawCwd, input.currentProjectCwd);
    if (cwd.length === 0) return;

    const existing = findProjectByPath(
      projects.filter((project) => project.environmentId === input.environmentId),
      cwd,
    );
    if (existing) {
      // Adding an archived project's folder again brings the project back.
      if (existing.archivedAt != null) {
        void updateProject({
          environmentId: existing.environmentId,
          input: { projectId: existing.id, archived: false },
        }).then((result) => reportProjectFailure(webT("palette.unarchiveFailed"), result));
      }
      const latestThread = getLatestThreadForProject(
        topLevelThreadCandidates(allThreads).filter(
          (thread) => thread.environmentId === existing.environmentId,
        ),
        existing.id,
        clientSettings.sidebarThreadSortOrder,
      );
      if (latestThread && latestThread.settledOverride !== "settled") {
        await navigate({
          to: "/$environmentId/$threadId",
          params: buildThreadRouteParams(
            scopeThreadRef(latestThread.environmentId, latestThread.id),
          ),
        });
      } else {
        const navigationResult = await settlePromise(() =>
          handleNewThread(scopeProjectRef(existing.environmentId, existing.id)),
        );
        if (navigationResult._tag === "Failure") {
          const error = squashAtomCommandFailure(navigationResult);
          toastManager.add(
            stackedThreadToast({
              type: "error",
              title: webT("palette.openProjectFailed"),
              description: error instanceof Error ? error.message : webT("pullRequestPanel.genericError"),
            }),
          );
          return;
        }
      }
      setOpen(false);
      return;
    }

    if (!readEnvironmentScope(input.environmentId, AuthOrchestrationOperateScope)) {
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: webT("palette.cannotAddProject"),
          description: webT("search.palette.cannotAddProjects"),
        }),
      );
      return;
    }
    const projectId = newProjectId();
    const createResult = await createProject({
      environmentId: input.environmentId,
      input: {
        projectId,
        title: inferProjectTitleFromPath(cwd),
        workspaceRoot: cwd,
        createWorkspaceRootIfMissing: !readEnvironmentProxiedByHub(input.environmentId),
        defaultModelSelection: null,
      },
    });
    if (createResult._tag === "Failure") {
      if (!isAtomCommandInterrupted(createResult)) {
        const error = squashAtomCommandFailure(createResult);
        toastManager.add(
          stackedThreadToast({
            type: "error",
            title: webT("settings.projects.add.errAddToastTitle"),
            description: error instanceof Error ? error.message : webT("pullRequestPanel.genericError"),
          }),
        );
      }
      return;
    }

    const navigationResult = await settlePromise(() =>
      handleNewThread(scopeProjectRef(input.environmentId, projectId)),
    );
    if (navigationResult._tag === "Failure") {
      const error = squashAtomCommandFailure(navigationResult);
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: webT("settings.projects.add.errAddToastTitle"),
          description: error instanceof Error ? error.message : webT("pullRequestPanel.genericError"),
        }),
      );
      return;
    }
    setOpen(false);
  };
  const handleAddProject = async (rawCwd: string) => {
    if (!browseEnvironmentId) return;
    await handleAddProjectForEnvironment({
      environmentId: browseEnvironmentId,
      rawCwd,
      platform: browseEnvironmentPlatform,
      currentProjectCwd: currentProjectCwdForBrowse,
    });
  };
  const newProjectPublishTargets =
    newProjectFlow === null
      ? []
      : getNewProjectPublishTargets(
          sourceControlDiscovery.data ?? null,
          offerSettingsFor(newProjectFlow.environmentId),
        );
  const newProjectPublishTarget = getNewProjectPublishTarget(
    newProjectPublishTargets,
    newProjectPublishKind,
  );
  const newProjectName = query.trim();
  const canSubmitNewProject =
    newProjectFlow !== null &&
    newProjectName.length > 0 &&
    !isCreatingNewProject &&
    canCreateProjectInEnvironment(browseEnvironment?.connection.phase);
  async function submitNewProject(): Promise<void> {
    if (newProjectFlow === null || !canSubmitNewProject || newProjectSubmittingRef.current) {
      return;
    }
    newProjectSubmittingRef.current = true;
    setIsCreatingNewProject(true);
    const created = await settlePromise(() =>
      createNewProject({
        environmentId: newProjectFlow.environmentId,
        name: newProjectName,
        publishTo: newProjectPublishes ? newProjectPublishTarget : null,
      }),
    );
    newProjectSubmittingRef.current = false;
    setIsCreatingNewProject(false);
    if (created._tag === "Failure") throw squashAtomCommandFailure(created);
    if (created.value) setOpen(false);
  }
  function getDefaultCloneDestination(
    environmentId: EnvironmentId,
    remoteUrl: string,
    repository?: string,
  ): string {
    const environment = environments.find((candidate) => candidate.environmentId === environmentId);
    return getCloneDestinationPath(
      getAddProjectInitialQueryForEnvironment(environmentId),
      getCloneDirectoryPath(
        remoteUrl,
        environment?.serverConfig?.settings.ghqCloneLayout === true,
        repository,
      ),
    );
  }
  async function submitAddProjectCloneFlow(destinationPathInput?: string): Promise<void> {
    if (!addProjectCloneFlow) {
      return;
    }
    if (!canCreateProjectInEnvironment(browseEnvironment?.connection.phase)) {
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: webT("palette.environmentUnavailable"),
          description: webT("palette.environmentNotConnected", { environment: browseEnvironment?.label ?? webT("palette.selectedEnvironment") }),
        }),
      );
      return;
    }

    if (addProjectCloneFlow.step === "repository") {
      const rawRepository = query.trim();
      if (rawRepository.length === 0 || isRemoteProjectLookingUp) {
        return;
      }

      const incompleteOwnerMessage = githubIncompleteOwnerRepositoryMessage(
        addProjectCloneFlow.source,
        rawRepository,
      );
      if (incompleteOwnerMessage) {
        toastManager.add(
          stackedThreadToast({
            type: "error",
            title: webT("palette.repositoryIncomplete"),
            description: incompleteOwnerMessage,
          }),
        );
        return;
      }

      const provider = addProjectRemoteSourceProvider(addProjectCloneFlow.source);
      if (!provider) {
        const remoteUrl = normalizePastedCloneUrl(rawRepository);
        const destinationPath = getDefaultCloneDestination(
          addProjectCloneFlow.environmentId,
          remoteUrl,
        );
        setAddProjectCloneFlow({
          step: "confirm",
          environmentId: addProjectCloneFlow.environmentId,
          source: addProjectCloneFlow.source,
          repositoryInput: rawRepository,
          repository: null,
          remoteUrl,
        });
        setHighlightedItemValue(null);
        setQuery(destinationPath);
        setBrowseGeneration((generation) => generation + 1);
        return;
      }

      setIsRemoteProjectLookingUp(true);
      const lookupGeneration = ++cloneLookupGeneration.current;
      const lookupResult = await lookupRepository({
        environmentId: addProjectCloneFlow.environmentId,
        input: {
          provider,
          repository: rawRepository,
        },
      });
      if (lookupGeneration !== cloneLookupGeneration.current) return;
      setIsRemoteProjectLookingUp(false);
      if (lookupResult._tag === "Failure") {
        if (!isAtomCommandInterrupted(lookupResult)) {
          toastManager.add(
            stackedThreadToast({
              type: "error",
              title: webT("palette.lookupFailed"),
              description: errorMessage(squashAtomCommandFailure(lookupResult)),
            }),
          );
        }
        return;
      }
      const repository = lookupResult.value;
      const remoteUrl = getDefaultCloneUrl(repository);
      const destinationPath = getDefaultCloneDestination(
        addProjectCloneFlow.environmentId,
        remoteUrl,
        repository.nameWithOwner,
      );
      setAddProjectCloneFlow({
        step: "confirm",
        environmentId: addProjectCloneFlow.environmentId,
        source: addProjectCloneFlow.source,
        repositoryInput: rawRepository,
        repository,
        remoteUrl,
      });
      setHighlightedItemValue(null);
      setQuery(destinationPath);
      setBrowseGeneration((generation) => generation + 1);
      return;
    }

    const rawDestination = (destinationPathInput ?? query).trim();
    if (
      !readEnvironmentScope(addProjectCloneFlow.environmentId, AuthSourceControlWriteScope) ||
      !readEnvironmentScope(addProjectCloneFlow.environmentId, AuthOrchestrationOperateScope)
    ) {
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: webT("palette.cloneUnavailable"),
          description: webT("search.palette.needsSourceControl"),
        }),
      );
      return;
    }
    if (rawDestination.length === 0 || isRemoteProjectCloning) return;

    if (isUnsupportedWindowsProjectPath(rawDestination, browseEnvironmentPlatform)) {
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: webT("palette.cloneFailed"),
          description: webT("palette.windowsPathsOnly"),
        }),
      );
      return;
    }

    if (isExplicitRelativeProjectPath(rawDestination) && !currentProjectCwdForBrowse) {
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: webT("palette.cloneFailed"),
          description: webT("search.palette.relativeNeedsProject"),
        }),
      );
      return;
    }

    const destinationPath = resolveProjectPathForDispatch(
      rawDestination,
      currentProjectCwdForBrowse,
    );
    if (destinationPath.length === 0) {
      return;
    }

    // Older servers lack clone tracking; wait for the blocking clone before adding the project.
    if (
      browseEnvironment?.serverConfig &&
      browseEnvironment.serverConfig.environment.capabilities.projectCloneTracking !== true
    ) {
      setIsRemoteProjectCloning(true);
      const cloneResult = await cloneRepository({
        environmentId: addProjectCloneFlow.environmentId,
        input: {
          remoteUrl: addProjectCloneFlow.remoteUrl,
          destinationPath,
        },
      });
      setIsRemoteProjectCloning(false);
      if (cloneResult._tag === "Failure") {
        if (!isAtomCommandInterrupted(cloneResult)) {
          toastManager.add(
            stackedThreadToast({
              type: "error",
              title: webT("palette.cloneFailed"),
              description: errorMessage(squashAtomCommandFailure(cloneResult)),
            }),
          );
        }
        return;
      }
      await handleAddProject(cloneResult.value.cwd);
      return;
    }

    setIsRemoteProjectCloning(true);
    const startResult = await startProjectClone({
      environmentId: addProjectCloneFlow.environmentId,
      input: {
        projectId: newProjectId(),
        title: inferProjectTitleFromPath(destinationPath),
        // oxlint-disable-next-line react/purity -- runs in an event handler (oxc#27309)
        createdAt: new Date().toISOString(),
        remoteUrl: addProjectCloneFlow.remoteUrl,
        destinationPath,
      },
    });
    setIsRemoteProjectCloning(false);
    if (startResult._tag === "Failure") {
      if (!isAtomCommandInterrupted(startResult)) {
        toastManager.add(
          stackedThreadToast({
            type: "error",
            title: webT("palette.cloneFailed"),
            description: errorMessage(squashAtomCommandFailure(startResult)),
          }),
        );
      }
      return;
    }
    setOpen(false);
  }
  return {
    canSubmitNewProject,
    handleAddProject,
    handleAddProjectForEnvironment,
    newProjectName,
    newProjectPublishTarget,
    newProjectPublishTargets,
    submitAddProjectCloneFlow,
    submitNewProject,
  };
}

export type PaletteProjectSubmitBag = ReturnType<typeof createPaletteProjectSubmit>;
