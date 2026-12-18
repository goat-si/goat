import { initialDraftMachine } from "./initialDraftMachine";
import {
  noProjectStartLocation,
  rememberNewTaskStartLocation,
  startLocationFromRef,
} from "./new-task-start-locations";
import { persistenceEnabled } from "@goat2/client/persistence";
import { ActiveNewTaskContext } from "../../state/active-new-task";
import * as Dialog from "../../components/ui/Dialog";
import React, { useCallback, useEffect, useMemo } from "react";
import { refuseSideChatWithoutThread } from "./newDraftSideChat";
import type {
  EnvironmentId,
  ModelSelection,
  ProviderInteractionMode,
  ProviderOptionSelection,
  RuntimeMode,
} from "@goat2/contracts";
import {
  CommandId,
  DEFAULT_PROVIDER_INTERACTION_MODE,
  DEFAULT_RUNTIME_MODE,
  MessageId,
  ThreadId,
} from "@goat2/contracts";
import { threadContextsOutsideEnvironment } from "@goat2/shared/composerContextReferences";
import { useThreadContextHosts } from "../../lib/useThreadContextHosts";
import * as Arr from "effect/Array";
import { pipe } from "effect/Function";
import { useServerConfigs } from "../../state/entities";
import type { TurnCommandMetadata } from "../../lib/commandMetadata";
import type { DraftComposerAttachment } from "../../lib/composerImages";
import {
  buildModelOptions,
  groupByProvider,
  resolveDefaultableModelSelection,
  resolveNewTaskModelSelection,
  resolveSelectableModelSelection,
  serverConfigForCwd,
} from "../../lib/modelOptions";
import { scopedProjectKey } from "../../lib/scopedEntities";
import { projectEnvironment } from "../../state/projects";
import { useEnvironmentQuery } from "../../state/query";
import { useAtomCommand } from "../../state/use-atom-command";
import {
  appendComposerDraftAttachments,
  type ComposerDraftInsertion,
  type ComposerDraftWorkspaceSelection,
  clearComposerDraft,
  createNewTaskDraft,
  getComposerDraftSnapshot,
  isComposerDraftEmpty,
  isNewTaskDraftKey,
  removeComposerDraftAttachment,
  replaceComposerDraftAttachments,
  retargetNewTaskDraft,
  scheduleUnusedComposerAttachmentCleanup,
  setComposerDraftText,
  setComposerDraftContext,
  setStickyComposerModelSelection,
  updateComposerDraftSettings,
  useComposerDraft,
  useStickyComposerModelSelection,
} from "../../state/use-composer-drafts";
import {
  capturePendingTaskEditorWriteBaseline,
  flushPendingTaskEditorWrite,
} from "../../state/pending-task-editor-writes";
import {
  rememberModelOptions,
  withRememberedModelOptions,
} from "../../state/use-model-option-memory";
import { useBranches, usePaginatedBranches } from "../../state/queries";
import { vcsEnvironment } from "../../state/vcs";
import { flattenQueuedThreadMessages, type QueuedThreadMessage } from "../../state/thread-outbox";
import {
  holdEditingQueuedMessage,
  releaseEditingQueuedMessage,
  useThreadOutboxMessages,
} from "../../state/use-thread-outbox";
import {
  setPendingConnectionError,
  useRemoteConnectionStatus,
  useSavedRemoteConnections,
} from "../../state/use-remote-environment-registry";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@goat2/client-runtime/state/runtime";
import { EnvironmentProject } from "@goat2/client-runtime/state/shell";
import { type VcsRef } from "@goat2/client-runtime/state/vcs";
import { useHomeProjectScopes } from "../home/useHomeProjectScopes";
import {
  providerOffersPlan,
  resolveProviderInteractionMode,
} from "../../state/legacy-plan-mode";
import {
  resolveNewTaskBranchWorktreePath,
  resolveNewTaskDraftWorkspace,
} from "./new-task-context-presentation";
import {
  isSameRepository,
  matchCarriedFleetProject,
  resolveEnvironmentProjectMatch,
} from "./new-task-project-selection";
import { useNewTaskRouteFlow } from "./use-new-task-route-flow";
import { useNewTaskProjectDefaults } from "./use-new-task-project-defaults";
import { findQueuedPendingTask, pendingTaskDraftKey, pendingProject } from "./new-task-pending-task";
import { resolveProjectThreadCreationBranch } from "./projectThreadCreationValidation";
import { newTaskEnvironmentOptions } from "./new-task-environment-options";
import {
  buildNewTaskFleetThreadStart,
  fleetCheckoutBranch,
  useNewTaskFleet,
  useNewTaskProjects,
} from "./use-new-task-fleet";

import type {
  NewTaskFleetSwitchOutcome,
  NewTaskFlowContextValue,
  WorkspaceMode,
} from "./new-task-flow-types";

// Track ownership across providers so old unmount flushes cannot drop newer drafts or drain locks.
let activeEditingMessageId: string | null = null;

const NewTaskFlowContext = React.createContext<NewTaskFlowContextValue | null>(null);

export function NewTaskFlowProvider(
  props: React.PropsWithChildren<{
    active?: boolean;
    /** Choose project is open: its project list loads even before a draft exists (#5610). */
    pickingProject?: boolean;
    flowKey?: string;
    routeDraftId?: string;
    routePendingTaskId?: string;
  }>,
) {
  const isActive = props.active !== false;
  const projects = useNewTaskProjects();
  const { savedConnectionsById } = useSavedRemoteConnections();
  // Read-only, so Choose project lists projects before a draft exists without starting one (#5610).
  const projectScopes = useHomeProjectScopes(projects, isActive || props.pickingProject === true);

  const routeFlow = useNewTaskRouteFlow(props, projects);
  const { flowKey, state: flowState, read: readFlow, update: updateFlow } = routeFlow;
  const {
    environmentId: selectedEnvironmentIdOverride,
    projectKey: selectedProjectKey,
    draftKey: activeDraftKey,
    submitting,
    expandedProvider,
    editingPendingTask,
    switchingToEnvironmentId,
  } = flowState;
  const setSelectedEnvironmentId = (environmentId: EnvironmentId | null) =>
    updateFlow({ environmentId });
  const setSelectedProjectKey = (projectKey: string | null) => updateFlow({ projectKey });
  const setActiveDraftKey = (draftKey: string | null) => updateFlow({ draftKey });
  const setSubmitting = (submitting: boolean) => updateFlow({ submitting });
  const setExpandedProvider = (expandedProvider: string | null) => updateFlow({ expandedProvider });
  const setEditingPendingTask = (editingPendingTask: QueuedThreadMessage | null) =>
    updateFlow({ editingPendingTask });
  const draftStamp = useComposerDraft(activeDraftKey).project;
  const stampedProject =
    editingPendingTask || !draftStamp
      ? undefined
      : projects.find(
          (project) =>
            project.environmentId === draftStamp.environmentId &&
            project.id === draftStamp.projectId,
        ) ?? startLocationFromRef(draftStamp) ?? undefined;
  const selectedEnvironmentId =
    stampedProject?.environmentId ??
    selectedEnvironmentIdOverride ??
    projects[0]?.environmentId ??
    null;
  // A project or environment a person picked (or a saved draft reopened), as opposed to the first project's
  // environment the flow falls back to; Add project keeps only a chosen one when it is offline (#5649).
  const selectedEnvironmentChosen =
    selectedProjectKey !== null ||
    selectedEnvironmentIdOverride !== null ||
    (props.routeDraftId !== undefined && stampedProject !== undefined);
  const editor = useMemo(
    () => ({
      flowKey,
      message: React.createRef<QueuedThreadMessage | null>(),
      revision: { current: Promise.resolve(0) },
      flush: React.createRef<(() => void) | null>(),
    }),
    [flowKey],
  );
  const {
    message: editingPendingTaskRef,
    revision: editingRevisionRef,
    flush: editingFlushRef,
  } = editor;

  const projectsForEnvironment = pipe(
    projects,
    Arr.filter((project) => project.environmentId === selectedEnvironmentId),
  );

  const editingPendingProject = pendingProject(editingPendingTask);

  const selectedProject =
    routeFlow.pending || routeFlow.unopenableRouteDraft !== null
      ? null
      : (stampedProject ??
        projectsForEnvironment.find(
          (project) => scopedProjectKey(project.environmentId, project.id) === selectedProjectKey,
        ) ??
        // Pin queued edits to their original project when its shell is missing; fallback would silently retarget them.
        (editingPendingProject !== null &&
        selectedProjectKey ===
          scopedProjectKey(editingPendingProject.environmentId, editingPendingProject.id)
          ? editingPendingProject
          : selectedProjectKey === null
            ? (projectsForEnvironment[0] ?? null)
            : null));

  const serverConfigs = useServerConfigs();
  const { connectedEnvironments } = useRemoteConnectionStatus();
  const fleet = useNewTaskFleet({
    isActive: isActive || props.pickingProject === true,
    selectedEnvironmentId,
    connectedEnvironments,
    pairedEnvironmentIds: Object.keys(savedConnectionsById),
    serverConfigs,
  });
  const { machines: fleetMachines, target: fleetTarget, serverConfig: fleetServerConfig } = fleet;
  const verifiedThreadHosts = useThreadContextHosts(
    isActive && fleetTarget === null ? (selectedProject?.environmentId ?? null) : null,
  );
  const storedStickyModelSelection = useStickyComposerModelSelection();
  const projectDefaults = useNewTaskProjectDefaults(
    isActive ? selectedProject : null,
    fleetTarget === null ? undefined : { serverConfig: fleetServerConfig },
  );
  const isScratchDraft = projectDefaults.isScratch;
  const selectedProjectDraftKey = editingPendingTask
    ? pendingTaskDraftKey(editingPendingTask.messageId)
    : selectedProject
      ? activeDraftKey
      : null;

  useEffect(() => {
    if (
      props.active === false ||
      props.routeDraftId !== undefined ||
      props.routePendingTaskId !== undefined ||
      activeDraftKey !== null ||
      readFlow().draftKey !== null ||
      editingPendingTask !== null ||
      selectedProject === null
    ) {
      return;
    }
    setActiveDraftKey(
      createNewTaskDraft({
        environmentId: selectedProject.environmentId,
        projectId: selectedProject.id,
      }),
    );
  }, [
    activeDraftKey,
    editingPendingTask,
    readFlow,
    selectedProject,
    props.active,
    props.routeDraftId,
    props.routePendingTaskId,
    setActiveDraftKey,
  ]);
  const activePendingKey =
    props.active === false
      ? null
      : props.routePendingTaskId
        ? `pending-task:${props.routePendingTaskId}`
        : props.routeDraftId
          ? `draft-task:${props.routeDraftId}`
          : editingPendingTask
            ? `pending-task:${editingPendingTask.messageId}`
            : selectedProjectDraftKey
              ? `draft-task:${selectedProjectDraftKey}`
              : null;
  const activeNewTask = React.useMemo(
    () => (props.active === false ? null : { pendingKey: activePendingKey }),
    [props.active, activePendingKey],
  );
  const selectedProjectDraft = useComposerDraft(selectedProjectDraftKey);
  const prompt = selectedProjectDraft.text;
  const attachments = selectedProjectDraft.attachments;
  const pairedProject = fleetTarget === null ? selectedProject : null;
  const projectGitStatus = useEnvironmentQuery(
    props.active !== false && pairedProject !== null && pairedProject.workspaceRoot !== ""
      ? vcsEnvironment.status({
          environmentId: pairedProject.environmentId,
          input: { cwd: pairedProject.workspaceRoot },
        })
      : null,
  );
  const branchEnvironmentId =
    fleetTarget?.transportEnvironmentId ?? selectedProject?.environmentId ?? null;
  const branchMachine = fleetTarget?.machine ?? null;
  // The unfiltered ref list also provides repository capability while offline.
  const projectBranches = useBranches({
    environmentId: isActive ? branchEnvironmentId : null,
    cwd: isActive ? selectedProject?.workspaceRoot || null : null,
    machine: branchMachine,
  });
  const knownIsGitRepo = projectGitStatus.data?.isRepo ?? projectBranches.data?.isRepo ?? null;
  const isGitRepo = knownIsGitRepo ?? true;
  const { projectSettings, defaultWorkspaceMode, defaultWorkspaceModeSettled } = projectDefaults;
  const canChooseWorkspace = !isScratchDraft;
  const branchState = usePaginatedBranches({
    environmentId: isActive ? branchEnvironmentId : null,
    cwd: isActive ? selectedProject?.workspaceRoot || null : null,
    machine: branchMachine,
  });
  const branchesLoading = branchState.isPending && branchState.data === null;
  const allBranchRefs = branchState.refs;
  const availableBranches = pipe(
    allBranchRefs,
    Arr.filter((branch) => !branch.isRemote),
  );
  const currentCheckoutBranchName =
    projectGitStatus.data?.refName ?? (fleetTarget ? fleetCheckoutBranch(projectBranches.data) : null);

  const resolveWorkspaceSelection = (selection: ComposerDraftWorkspaceSelection | undefined) =>
    resolveNewTaskDraftWorkspace({
      selection,
      canChooseWorkspace,
      defaultMode: defaultWorkspaceMode,
      defaultModeSettled: defaultWorkspaceModeSettled,
      isGitRepo,
      branches: allBranchRefs,
      projectCwd: selectedProject?.workspaceRoot ?? null,
    });
  const workspaceSelection = resolveWorkspaceSelection(selectedProjectDraft.workspaceSelection);
  const workspaceMode = workspaceSelection.mode;
  const selectedBranchName = workspaceSelection.branch;
  const selectedWorktreePath = workspaceSelection.worktreePath;
  // A new worktree does not exist yet, so the project root stands in for it.
  const workspaceCwd =
    (workspaceMode === "worktree"
      ? selectedProject?.workspaceRoot
      : (selectedWorktreePath ?? selectedProject?.workspaceRoot)) || null;
  const selectedEnvironmentServerConfig = serverConfigForCwd(
    projectDefaults.serverConfig,
    workspaceCwd,
  );
  // Keep the user's explicit choice separate from the resolved display value:
  // only the explicit flag is ever written back to the draft, so the resolved
  // value keeps tracking the server setting when the config loads late.
  const draftStartFromOrigin = selectedProjectDraft.workspaceSelection?.startFromOrigin;
  const startFromOrigin =
    isGitRepo && (draftStartFromOrigin ?? projectSettings.settings.newWorktreesStartFromOrigin);
  const defaultRuntimeMode = editingPendingTask
    ? (editingPendingTask.runtimeMode ?? DEFAULT_RUNTIME_MODE)
    : projectSettings.settings.defaultRuntimeMode;
  const runtimeMode = selectedProjectDraft.runtimeMode ?? defaultRuntimeMode;

  // Antigravity keeps unavailable selections so sign-out or a catalog change
  // cannot switch the user's model.
  const draftModelSelection = resolveSelectableModelSelection(
    selectedEnvironmentServerConfig,
    selectedProjectDraft.modelSelection ?? null,
    selectedProject?.id ?? null,
  );
  const projectDefaultModelSelection = resolveDefaultableModelSelection(
    selectedEnvironmentServerConfig,
    projectSettings.settings.defaultModelSelection,
    selectedProject?.id ?? null,
  );
  const stickyModelSelection = resolveDefaultableModelSelection(
    selectedEnvironmentServerConfig,
    storedStickyModelSelection,
    selectedProject?.id ?? null,
  );
  const modelOptions = buildModelOptions(
    selectedEnvironmentServerConfig,
    draftModelSelection ?? projectDefaultModelSelection ?? stickyModelSelection,
    undefined,
    selectedProject?.id ?? null,
  );

  const selectedModel = resolveNewTaskModelSelection({
    draftSelection: draftModelSelection,
    projectDefaultSelection: projectDefaultModelSelection,
    stickySelection: stickyModelSelection,
    modelOptions,
  });
  const selectedModelKey = selectedModel
    ? `${selectedModel.instanceId}:${selectedModel.model}`
    : null;

  const selectedModelOption =
    modelOptions.find(
      (option) =>
        selectedModel &&
        option.selection.instanceId === selectedModel.instanceId &&
        option.selection.model === selectedModel.model,
    ) ?? null;
  const selectedProviderStatus =
    selectedEnvironmentServerConfig?.providers.find(
      (provider) => provider.instanceId === selectedModel?.instanceId,
    ) ?? null;
  const planModeEnabled = providerOffersPlan(selectedProviderStatus);
  const interactionMode = planModeEnabled
    ? (selectedProjectDraft.interactionMode ?? DEFAULT_PROVIDER_INTERACTION_MODE)
    : DEFAULT_PROVIDER_INTERACTION_MODE;
  const setSelectedModelKey = (
    key: string | null,
    options?: ReadonlyArray<ProviderOptionSelection>,
  ) => {
    if (!key || !selectedProjectDraftKey) {
      return;
    }
    const option = modelOptions.find((candidate) => candidate.key === key);
    if (!option) {
      return;
    }
    const selection = withRememberedModelOptions(
      options ? { ...option.selection, options } : option.selection,
    );
    updateComposerDraftSettings(selectedProjectDraftKey, {
      modelSelection: selection,
    });
    setStickyComposerModelSelection(selection);
  };
  const setSelectedModelOptions = (options: ReadonlyArray<ProviderOptionSelection> | undefined) => {
    if (!selectedModel || !selectedProjectDraftKey) {
      return;
    }
    const nextSelection: ModelSelection = options
      ? { ...selectedModel, options }
      : {
          instanceId: selectedModel.instanceId,
          model: selectedModel.model,
        };
    updateComposerDraftSettings(selectedProjectDraftKey, {
      modelSelection: nextSelection,
    });
    // Enabling pins an ordinary effort. Do not teach another draft that implicit choice.
    if (persistenceEnabled(nextSelection) !== persistenceEnabled(selectedModel)) return;
    rememberModelOptions(selectedModel.instanceId, selectedModel.model, options ?? []);
    setStickyComposerModelSelection(nextSelection);
  };

  const providerGroups = groupByProvider(modelOptions);
  const setPrompt = (value: string) => {
    if (!selectedProjectDraftKey) {
      return;
    }
    setComposerDraftText(selectedProjectDraftKey, value);
  };
  const replaceAttachments = (nextAttachments: ReadonlyArray<DraftComposerAttachment>) => {
    if (!selectedProjectDraftKey) {
      return;
    }
    replaceComposerDraftAttachments(selectedProjectDraftKey, nextAttachments);
  };
  const appendAttachments = (
    nextAttachments: ReadonlyArray<DraftComposerAttachment>,
    insertion?: ComposerDraftInsertion,
  ): number => {
    if (!selectedProjectDraftKey) {
      return 0;
    }
    return appendComposerDraftAttachments(selectedProjectDraftKey, nextAttachments, {
      appendReference: true,
      insertion,
    });
  };
  const removeAttachment = (imageId: string) => {
    if (!selectedProjectDraftKey) {
      return;
    }
    removeComposerDraftAttachment(selectedProjectDraftKey, imageId);
  };
  const clearAttachments = () => {
    if (!selectedProjectDraftKey) {
      return;
    }
    replaceComposerDraftAttachments(selectedProjectDraftKey, []);
  };
  const carryDraftContentTo = (
    project: EnvironmentProject,
    options?: Parameters<typeof retargetNewTaskDraft>[2],
  ) => {
    const target = { environmentId: project.environmentId, projectId: project.id };
    const currentDraftKey = readFlow().draftKey;
    if (currentDraftKey !== null && isNewTaskDraftKey(currentDraftKey)) {
      retargetNewTaskDraft(currentDraftKey, target, options);
    } else if (!editingPendingTaskRef.current) {
      setActiveDraftKey(createNewTaskDraft(target));
    }
  };

  const openScratch = useAtomCommand(projectEnvironment.openScratch, { reportFailure: false });
  const setSwitchingToEnvironmentId = (switchingToEnvironmentId: EnvironmentId | null) =>
    updateFlow({ switchingToEnvironmentId });
  const { request: latestSwitchRef } = useMemo(
    () => ({ flowKey, request: React.createRef<object | null>() }),
    [flowKey],
  );
  // A person's own pick wins over a machine still opening: its late answer must not move the draft.
  const cancelPendingSwitch = () => {
    latestSwitchRef.current = null;
    if (readFlow().switchingToEnvironmentId !== null) setSwitchingToEnvironmentId(null);
  };
  const setProject = (project: EnvironmentProject) => {
    if (startLocationFromRef({ environmentId: project.environmentId, projectId: project.id })) rememberNewTaskStartLocation(project);
    cancelPendingSwitch();
    carryDraftContentTo(project);
    updateFlow({
      environmentId: project.environmentId,
      projectKey: scopedProjectKey(project.environmentId, project.id),
    });
  };
  const selectEnvironment = (environmentId: EnvironmentId) => {
    cancelPendingSwitch();
    const match = resolveEnvironmentProjectMatch(
      projects.filter((project) => project.environmentId === environmentId),
      selectedProject,
    );
    if (match) {
      // A name or title match may be another repository, which must not receive the PR checkout.
      carryDraftContentTo(match, {
        keepPullRequestWorkspace: isSameRepository(match, selectedProject),
      });
    }
    setSelectedEnvironmentId(environmentId);
    setSelectedProjectKey(match ? scopedProjectKey(match.environmentId, match.id) : null);
  };
  // A fleet machine's one copy of the draft's project takes the draft (its PR checkout cannot be prepared there); without
  // one the draft stays and the person picks a project there. Not while a queued task is edited (it starts from the outbox).
  const switchToFleetMachine = async (
    environmentId: EnvironmentId,
  ): Promise<NewTaskFleetSwitchOutcome> => {
    if (editingPendingTask !== null) return "failed";
    if (environmentId === selectedEnvironmentId && selectedProject !== null) {
      cancelPendingSwitch();
      return "switched";
    }
    const request = {};
    latestSwitchRef.current = request;
    setSwitchingToEnvironmentId(environmentId);
    const opened = await fleet.open(environmentId, () => latestSwitchRef.current === request);
    if (latestSwitchRef.current !== request) return "failed";
    latestSwitchRef.current = null;
    setSwitchingToEnvironmentId(null);
    if (opened === null) return "failed";
    // Only a No project draft moves to No project; any other draft without a copy there picks a destination.
    if (isScratchDraft) {
      const project = noProjectStartLocation(environmentId);
      rememberNewTaskStartLocation(project);
      carryDraftContentTo(project);
      updateFlow({ environmentId, projectKey: scopedProjectKey(project.environmentId, project.id) });
      return "switched";
    }
    const match = matchCarriedFleetProject(opened, selectedProject);
    if (match === null) return "chooseProject";
    carryDraftContentTo(match);
    updateFlow({ environmentId, projectKey: scopedProjectKey(match.environmentId, match.id) });
    return "switched";
  };
  const switchEnvironment = async (environmentId: EnvironmentId): Promise<boolean> => {
    if (fleet.isListed(environmentId)) {
      return (await switchToFleetMachine(environmentId)) === "switched";
    }
    if (environmentId === selectedEnvironmentId) {
      latestSwitchRef.current = null;
      setSwitchingToEnvironmentId(null);
      return true;
    }
    if (!isScratchDraft) {
      selectEnvironment(environmentId);
      return true;
    }
    if (!serverConfigs.get(environmentId)?.scratchWorkspaceRoot) {
      setProject(noProjectStartLocation(environmentId));
      return true;
    }
    const request = {};
    latestSwitchRef.current = request;
    setSwitchingToEnvironmentId(environmentId);
    const result = await openScratch({ environmentId, input: {} });
    if (latestSwitchRef.current !== request) return false;
    latestSwitchRef.current = null;
    setSwitchingToEnvironmentId(null);
    if (result._tag === "Success") {
      setProject(result.value);
      return true;
    }
    if (!isAtomCommandInterrupted(result)) {
      const error = squashAtomCommandFailure(result);
      Dialog.alert(
        "Could not switch machine",
        error instanceof Error
          ? error.message
          : "The folder for threads without a project could not be created.",
      );
    }
    return false;
  };
  const setWorkspaceMode = (mode: WorkspaceMode) => {
    if (!selectedProjectDraftKey) {
      return;
    }
    if (!selectedProject) {
      return;
    }
    updateComposerDraftSettings(selectedProjectDraftKey, {
      workspaceSelection: {
        mode,
        branch: mode === "local" ? null : selectedBranchName,
        worktreePath: mode === "local" ? null : selectedWorktreePath,
        ...(mode === "local" ? { followsCurrentCheckout: true } : {}),
        ...(draftStartFromOrigin !== undefined ? { startFromOrigin: draftStartFromOrigin } : {}),
      },
    });
  };

  const selectBranch = (branch: VcsRef) => {
    if (!selectedProject || !selectedProjectDraftKey) {
      return;
    }
    updateComposerDraftSettings(selectedProjectDraftKey, {
      workspaceSelection: {
        mode: workspaceMode,
        branch: branch.name,
        worktreePath: resolveNewTaskBranchWorktreePath({
          workspaceMode,
          projectCwd: selectedProject.workspaceRoot,
          branchWorktreePath: branch.worktreePath,
        }),
        ...(draftStartFromOrigin !== undefined ? { startFromOrigin: draftStartFromOrigin } : {}),
      },
    });
  };

  const setStartFromOrigin = (value: boolean) => {
    if (!selectedProjectDraftKey) {
      return;
    }
    updateComposerDraftSettings(selectedProjectDraftKey, {
      workspaceSelection: {
        mode: workspaceMode,
        branch: selectedProjectDraft.workspaceSelection?.branch ?? null,
        worktreePath: selectedProjectDraft.workspaceSelection?.worktreePath ?? null,
        followsCurrentCheckout: selectedProjectDraft.workspaceSelection?.followsCurrentCheckout,
        startFromOrigin: value,
      },
    });
  };

  const refreshBranches = branchState.refresh;
  const loadBranches = () => {
    if (!selectedProject) {
      return;
    }
    setPendingConnectionError(null);
    refreshBranches();
  };

  const setRuntimeMode = (value: RuntimeMode) => {
    if (selectedProjectDraftKey) {
      updateComposerDraftSettings(selectedProjectDraftKey, { runtimeMode: value });
    }
  };
  const setInteractionMode = (value: ProviderInteractionMode) => {
    if (selectedProjectDraftKey) {
      updateComposerDraftSettings(selectedProjectDraftKey, {
        interactionMode: resolveProviderInteractionMode(selectedProviderStatus, value),
      });
    }
  };

  const beginEditingPendingTask = (messageId: string): boolean => {
    const message = findQueuedPendingTask(messageId);
    if (!message?.creation) {
      return false;
    }
    const draftKey = pendingTaskDraftKey(message.messageId);
    if (isComposerDraftEmpty(getComposerDraftSnapshot(draftKey))) {
      setComposerDraftText(draftKey, message.text);
      setComposerDraftContext(draftKey, message.context);
      replaceComposerDraftAttachments(draftKey, message.attachments);
      updateComposerDraftSettings(draftKey, {
        modelSelection: message.modelSelection,
        runtimeMode: message.runtimeMode,
        interactionMode: message.interactionMode,
        workspaceSelection: {
          mode: message.creation.workspaceMode,
          branch: message.creation.branch,
          worktreePath: message.creation.worktreePath,
          startFromOrigin: message.creation.startFromOrigin ?? false,
          pullRequestReference: message.creation.pullRequestReference,
        },
      });
    }
    setSelectedEnvironmentId(message.environmentId);
    setSelectedProjectKey(scopedProjectKey(message.environmentId, message.creation.projectId));
    activeEditingMessageId = message.messageId;
    editingPendingTaskRef.current = message;
    editingRevisionRef.current = capturePendingTaskEditorWriteBaseline(message.messageId);
    setEditingPendingTask(message);
    holdEditingQueuedMessage(message.messageId);
    return true;
  };

  const buildPendingTaskMessage = (
    metadata: TurnCommandMetadata,
    options?: { readonly currentCheckoutBranch?: string | null },
  ): QueuedThreadMessage | null => {
    // A fleet machine's thread starts through its relaying host at once (buildFleetThreadStart), never from the outbox.
    if (!selectedProject || !selectedProjectDraftKey || fleetTarget !== null) {
      return null;
    }
    const draft = getComposerDraftSnapshot(selectedProjectDraftKey);
    const text = draft.text.trim();
    const draftModelSelection =
      resolveSelectableModelSelection(
        selectedEnvironmentServerConfig,
        draft.modelSelection ?? null,
        selectedProject.id,
      ) ?? selectedModel;
    if ((text.length === 0 && draft.attachments.length === 0) || !draftModelSelection) {
      return null;
    }
    if (refuseSideChatWithoutThread(text, editingPendingTask !== null)) return null;
    if (
      threadContextsOutsideEnvironment({
        text: draft.text,
        records: draft.context?.records ?? [],
        environmentId: selectedProject.environmentId,
        verifiedHosts: verifiedThreadHosts,
      }).length > 0
    ) {
      return null;
    }
    const workspaceSelection = resolveWorkspaceSelection(draft.workspaceSelection);
    const mode = workspaceSelection.mode;
    // When the selection is the stand-in built from the queued snapshot,
    // persist the original (possibly absent) snapshot values — the
    // stand-in's placeholder title/workspaceRoot must never be written back
    // as if they were real project metadata.
    const usingPendingSnapshot = selectedProject === editingPendingProject;
    const projectTitle = usingPendingSnapshot
      ? editingPendingTask?.creation?.projectTitle
      : selectedProject.title;
    const projectCwd = usingPendingSnapshot
      ? editingPendingTask?.creation?.projectCwd
      : selectedProject.workspaceRoot;
    return {
      environmentId: selectedProject.environmentId,
      threadId: ThreadId.make(metadata.threadId),
      messageId: MessageId.make(metadata.messageId),
      commandId: CommandId.make(metadata.commandId),
      text,
      attachments: draft.attachments,
      context: draft.context,
      modelSelection: draftModelSelection,
      runtimeMode: draft.runtimeMode ?? defaultRuntimeMode,
      interactionMode: resolveProviderInteractionMode(
        selectedEnvironmentServerConfig?.providers.find(
          (candidate) => candidate.instanceId === draftModelSelection.instanceId,
        ),
        draft.interactionMode,
      ),
      creation: {
        ...(editingPendingTask?.creation?.primaryHost
          ? { primaryHost: editingPendingTask.creation.primaryHost }
          : {}),
        projectId: selectedProject.id,
        ...(projectTitle !== undefined ? { projectTitle } : {}),
        ...(projectCwd !== undefined ? { projectCwd } : {}),
        workspaceMode: mode,
        ...(mode === "worktree" && workspaceSelection?.pullRequestReference
          ? { pullRequestReference: workspaceSelection.pullRequestReference }
          : {}),
        // Queued local tasks use drain-time checkout; snapshot branches only for immediate sends or explicit choices.
        branch: resolveProjectThreadCreationBranch({
          workspaceMode: mode,
          selectedBranch: workspaceSelection?.branch ?? null,
          currentCheckoutBranch: options?.currentCheckoutBranch ?? null,
        }),
        worktreePath: mode === "worktree" ? null : (workspaceSelection?.worktreePath ?? null),
        ...((workspaceSelection?.startFromOrigin ?? startFromOrigin)
          ? { startFromOrigin: true }
          : {}),
      },
      createdAt: metadata.createdAt,
    };
  };

  const buildFleetThreadStart: NewTaskFlowContextValue["buildFleetThreadStart"] = (metadata, uploadedAttachments, draftSnapshot) =>
    buildNewTaskFleetThreadStart({
      target: fleetTarget,
      project: selectedProject,
      draft: draftSnapshot ?? (selectedProjectDraftKey ? getComposerDraftSnapshot(selectedProjectDraftKey) : null),
      uploadedAttachments,
      resolveWorkspace: resolveWorkspaceSelection,
      metadata,
      serverConfig: selectedEnvironmentServerConfig,
      fallbackModel: selectedModel,
      defaultRuntimeMode,
      startFromOrigin,
    });
  const finishEditingPendingTask = () => {
    const editing = editingPendingTaskRef.current;
    editingPendingTaskRef.current = null;
    if (editing) {
      if (activeEditingMessageId === editing.messageId) activeEditingMessageId = null;
      clearComposerDraft(pendingTaskDraftKey(editing.messageId));
      releaseEditingQueuedMessage(editing.messageId);
      scheduleUnusedComposerAttachmentCleanup(editing.attachments);
    }
    setEditingPendingTask(null);
  };

  // End editing without saving if the queued task disappears; a later flush must not resurrect it.
  const queuedMessagesByThreadKey = useThreadOutboxMessages();
  useEffect(() => {
    const editing = editingPendingTaskRef.current;
    if (!editing) {
      return;
    }
    const stillQueued = flattenQueuedThreadMessages(queuedMessagesByThreadKey).some(
      (candidate) => candidate.messageId === editing.messageId,
    );
    if (!stillQueued) {
      finishEditingPendingTask();
    }
  }, [editingPendingTaskRef, finishEditingPendingTask, queuedMessagesByThreadKey]);

  useEffect(() => {
    editingFlushRef.current = () => {
      const editing = editingPendingTaskRef.current;
      if (!editing) {
        return;
      }
      editingPendingTaskRef.current = null;
      setEditingPendingTask(null);
      if (activeEditingMessageId === editing.messageId) {
        activeEditingMessageId = null;
      }

      const message = buildPendingTaskMessage({
        threadId: editing.threadId,
        commandId: editing.commandId,
        messageId: editing.messageId,
        createdAt: editing.createdAt,
      });

      if (!message) {
        // Keep unsendable edits and the drain lock so removed content cannot auto-send from a stale payload.
        return;
      }

      // Hand off pending saves to reopened editors; CAS still rejects unrelated edits, deletes and deliveries.
      void flushPendingTaskEditorWrite({
        message,
        baseline: editingRevisionRef.current,
        draftKey: pendingTaskDraftKey(editing.messageId),
      })
        .then((savedDraftStillCurrent) => {
          if (activeEditingMessageId === editing.messageId) {
            return;
          }
          if (!savedDraftStillCurrent) {
            return;
          }
          clearComposerDraft(pendingTaskDraftKey(editing.messageId));
          releaseEditingQueuedMessage(editing.messageId);
          scheduleUnusedComposerAttachmentCleanup(editing.attachments);
        })
        .catch((error) => {
          // Keep the draft and drain lock on failure so stale payloads cannot discard edits; reopening retries.
          console.warn("[new-task] failed to save edited pending task", error);
        });
    };
  }, [
    buildPendingTaskMessage,
    editingFlushRef,
    editingPendingTaskRef,
    editingRevisionRef,
    setEditingPendingTask,
  ]);
  const cancelEditingPendingTask = useCallback(() => {
    editingFlushRef.current?.();
  }, [editingFlushRef]);
  useEffect(() => {
    return () => editor.flush.current?.();
  }, [editor]);
  const scratchEnvironments = connectedEnvironments.filter((environment) => environment.connectionState === "connected");

  const environments = newTaskEnvironmentOptions({
    projects,
    selectedProject,
    savedConnectionsById,
    scratchEnvironments: isScratchDraft ? scratchEnvironments : null,
    fleetMachines: editingPendingTask === null ? fleetMachines : [],
    fleetTarget,
  });

  const value = {
    activeNewTask,
    projectScopes,
    selectedEnvironmentId,
    selectedEnvironmentChosen,
    selectedProjectKey,
    selectedModelKey,
    workspaceMode,
    isGitRepo,
    isGitRepoKnown: knownIsGitRepo !== null,
    canChooseWorkspace,
    selectedBranchName,
    workspaceCwd,
    resolveWorkspaceSelection,
    selectedWorktreePath,
    startFromOrigin,
    draftKey: selectedProjectDraftKey,
    pullRequestReference: selectedProjectDraft.workspaceSelection?.pullRequestReference,
    editingPendingTask,
    prompt,
    attachments,
    submitting,
    branchesLoading,
    availableBranches,
    currentCheckoutBranchName,
    runtimeMode,
    interactionMode,
    planModeEnabled,
    expandedProvider,
    environments,
    selectedProject,
    isScratchDraft,
    modelOptions,
    selectedModel,
    selectedModelOption,
    selectedProviderStatus,
    providerGroups,
    flowKey,
    unopenableRouteDraft: routeFlow.unopenableRouteDraft,
    setProject,
    getSelectedProjectKey: () => readFlow().projectKey,
    openMachineProjects: fleet.open,
    initializeMachine: (id, suggested, current) =>
      initialDraftMachine(id, suggested, current, projects, fleet.open, () => readFlow().projectKey, setProject),
    selectEnvironment,
    switchEnvironment,
    switchToFleetMachine,
    fleetTarget,
    environmentServerConfig: selectedEnvironmentServerConfig,
    buildFleetThreadStart,
    switchingToEnvironmentId,
    setSelectedModelKey,
    setWorkspaceMode,
    selectBranch,
    setStartFromOrigin,
    beginEditingPendingTask,
    finishEditingPendingTask,
    cancelEditingPendingTask,
    buildPendingTaskMessage,
    setPrompt,
    replaceAttachments,
    appendAttachments,
    removeAttachment,
    clearAttachments,
    setSubmitting,
    loadBranches,
    setRuntimeMode,
    setInteractionMode,
    setSelectedModelOptions,
    setExpandedProvider,
  } satisfies NewTaskFlowContextValue;

  return (
    <ActiveNewTaskContext value={activeNewTask}>
      <NewTaskFlowContext.Provider value={value}>{props.children}</NewTaskFlowContext.Provider>
    </ActiveNewTaskContext>
  );
}

export function useNewTaskFlow() {
  const value = React.use(NewTaskFlowContext);
  if (value === null) {
    throw new Error("useNewTaskFlow must be used within NewTaskFlowProvider.");
  }
  return value;
}
