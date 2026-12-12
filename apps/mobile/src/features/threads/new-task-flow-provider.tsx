import { ActiveNewTaskContext } from "../../state/active-new-task";
import * as Dialog from "../../components/ui/Dialog";
import React, { useCallback, useEffect, useMemo, useSyncExternalStore } from "react";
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
  repositoryGroupingKeyOf,
  ThreadId,
} from "@goat2/contracts";
import { threadContextsOutsideEnvironment } from "@goat2/shared/composerContextReferences";
import { useThreadContextHosts } from "../../lib/useThreadContextHosts";
import * as Arr from "effect/Array";
import { pipe } from "effect/Function";
import { useProjects, useQuietThreadShells, useServerConfigs } from "../../state/entities";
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
import { availableScratchWorkspaceRoot } from "@goat2/client-runtime/operations/projects";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@goat2/client-runtime/state/runtime";
import { EnvironmentProject } from "@goat2/client-runtime/state/shell";
import { type VcsRef } from "@goat2/client-runtime/state/vcs";
import { buildHomeProjectScopes, sortHomeProjectScopes } from "../home/homeThreadList";
import { useMobileProjectGroupingSettings } from "../../state/project-grouping";
import {
  providerOffersPlan,
  resolveProviderInteractionMode,
} from "../../state/legacy-plan-mode";
import {
  resolveNewTaskBranchWorktreePath,
  resolveNewTaskDraftWorkspace,
} from "./new-task-context-presentation";
import {
  findEnvironmentProjectMatch,
  isSameRepository,
  resolveEnvironmentProjectMatch,
  workspaceFolderName,
} from "./new-task-project-selection";
import { useNewTaskRouteFlow } from "./use-new-task-route-flow";
import { useNewTaskProjectDefaults } from "./use-new-task-project-defaults";
import { findQueuedPendingTask, pendingTaskDraftKey } from "./new-task-pending-task";
import { resolveProjectThreadCreationBranch } from "./projectThreadCreationValidation";
import {
  getMobileFleetSnapshots,
  holdMobileMachineInterest,
  subscribeMobileFleetSnapshots,
  type MobileFleetSnapshot,
} from "@goat2/client/fleet-interest";
import { useSafeGT } from "../../i18n/safeGT";
import { readMachineNewThreadOptionsCommand } from "../../state/machine-new-thread-options";
import { machineTransportId } from "../fleet/threadMachine";
import { encodeRemoteMachineThreadId } from "@goat2/client";
import { buildProjectThreadStartTurnInput } from "../../lib/projectThreadStartTurn";
import { queuedWorktreeBranchName } from "../../lib/queuedWorktreeBranch";
import {
  clearNewTaskFleetMachineOptions,
  listNewTaskFleetMachines,
  newTaskFleetMachineProjects,
  newTaskFleetMachineProjectsFrom,
  newTaskFleetMachineSelectable,
  newTaskFleetMachineServerConfig,
  newTaskFleetTarget,
  setNewTaskFleetMachineOptions,
  useNewTaskFleetMachineOptions,
  type NewTaskFleetMachine,
} from "./new-task-fleet-machines";

import type {
  NewTaskEnvironmentOption,
  NewTaskFleetSwitchOutcome,
  NewTaskFleetThreadStart,
  NewTaskFlowContextValue,
  WorkspaceMode,
} from "./new-task-flow-types";

// Track ownership across providers so old unmount flushes cannot drop newer drafts or drain locks.
let activeEditingMessageId: string | null = null;

const NewTaskFlowContext = React.createContext<NewTaskFlowContextValue | null>(null);

const NO_FLEET_SNAPSHOTS: ReadonlyArray<MobileFleetSnapshot> = [];
const subscribeNothing = () => () => {};
const readNoFleetSnapshots = () => NO_FLEET_SNAPSHOTS;

export function NewTaskFlowProvider(
  props: React.PropsWithChildren<{
    active?: boolean;
    flowKey?: string;
    routeDraftId?: string;
    routePendingTaskId?: string;
  }>,
) {
  const isActive = props.active !== false;
  const gt = useSafeGT();
  const shellProjects = useProjects();
  // The fleet machine New Thread last opened keeps its projects here (one machine at a time), so its project can be
  // selected, stamped on the draft and listed like a paired machine's.
  const fleetOptions = useNewTaskFleetMachineOptions();
  const fleetProjects = newTaskFleetMachineProjects(fleetOptions);
  const projects = fleetProjects.length === 0 ? shellProjects : [...shellProjects, ...fleetProjects];
  const threads = useQuietThreadShells(isActive);
  const { savedConnectionsById } = useSavedRemoteConnections();
  const groupingSettings = useMobileProjectGroupingSettings();

  const projectScopes = isActive
    ? sortHomeProjectScopes({
        scopes: buildHomeProjectScopes({
          projects,
          environmentId: null,
          projectGroupingMode: groupingSettings.sidebarProjectGroupingMode,
        }),
        threads,
        pendingTasks: [],
        projectSortOrder: "updated_at",
      })
    : [];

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
        );
  const selectedEnvironmentId =
    stampedProject?.environmentId ??
    selectedEnvironmentIdOverride ??
    projects[0]?.environmentId ??
    null;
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

  const editingPendingProject = ((): EnvironmentProject | null => {
    const creation = editingPendingTask?.creation;
    if (!editingPendingTask || !creation) {
      return null;
    }
    return {
      environmentId: editingPendingTask.environmentId,
      id: creation.projectId,
      title: creation.projectTitle ?? "Unknown project",
      workspaceRoot: creation.projectCwd ?? "",
      repositoryIdentity: null,
      defaultModelSelection: editingPendingTask.modelSelection ?? null,
      scripts: [],
      createdAt: editingPendingTask.createdAt,
      updatedAt: editingPendingTask.createdAt,
    };
  })();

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
  // The fleet the phone already follows (no frame of its own); read only while this New Thread is the active one.
  const fleetSnapshots = useSyncExternalStore(
    isActive ? subscribeMobileFleetSnapshots : subscribeNothing,
    isActive ? getMobileFleetSnapshots : readNoFleetSnapshots,
    isActive ? getMobileFleetSnapshots : readNoFleetSnapshots,
  );
  const fleetMachines = listNewTaskFleetMachines({
    snapshots: fleetSnapshots,
    connectedTransportIds: new Set(
      connectedEnvironments
        .filter((environment) => environment.connectionState === "connected")
        .map((environment) => String(environment.environmentId)),
    ),
    pairedEnvironmentIds: new Set(Object.keys(savedConnectionsById)),
    preferredTransportId:
      selectedEnvironmentId === null ? null : machineTransportId(selectedEnvironmentId),
  });
  // A fleet machine runs the new thread: its projects, models and branches come through the paired host that relays it.
  const fleetTarget = newTaskFleetTarget(selectedEnvironmentId, fleetMachines);
  const fleetTargetOptions =
    fleetTarget === null ? undefined : fleetOptions.get(String(fleetTarget.environmentId));
  const fleetServerConfig =
    fleetTarget === null
      ? null
      : newTaskFleetMachineServerConfig(
          serverConfigs.get(fleetTarget.transportEnvironmentId) ?? null,
          fleetTargetOptions?.providers ?? [],
        );
  const heldFleetTransport =
    isActive && fleetTarget !== null ? String(fleetTarget.transportEnvironmentId) : null;
  const heldFleetNodeId = fleetTarget?.machine.nodeId ?? null;
  const heldFleetName = fleetTarget?.machine.name ?? null;
  // oxlint-disable-next-line goat/react-effect-budget -- Holds the relaying host's link to New Thread's fleet machine (focus, opened once, which wakes an idle link) while this New Thread shows it, so the thread started there arrives at once; released when New Thread closes or another machine is chosen.
  useEffect(() => {
    if (heldFleetTransport === null || heldFleetNodeId === null || heldFleetName === null) return;
    return holdMobileMachineInterest(
      heldFleetTransport,
      { nodeId: heldFleetNodeId, name: heldFleetName },
      "focus",
      { open: true },
    );
  }, [heldFleetTransport, heldFleetNodeId, heldFleetName]);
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
  const projectGitStatus = useEnvironmentQuery(
    props.active !== false &&
      fleetTarget === null &&
      selectedProject !== null &&
      selectedProject.workspaceRoot !== ""
      ? vcsEnvironment.status({
          environmentId: selectedProject.environmentId,
          input: { cwd: selectedProject.workspaceRoot },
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
  // A fleet machine's checkout is read from its refs (no git_status of another machine without a thread there).
  const currentCheckoutBranchName =
    projectGitStatus.data?.refName ??
    (fleetTarget === null
      ? null
      : (projectBranches.data?.refs.find((ref) => ref.current && ref.isRemote !== true)?.name ??
        null));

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
    rememberModelOptions(selectedModel.instanceId, selectedModel.model, options ?? []);
    const nextSelection: ModelSelection = options
      ? { ...selectedModel, options }
      : {
          instanceId: selectedModel.instanceId,
          model: selectedModel.model,
        };
    updateComposerDraftSettings(selectedProjectDraftKey, {
      modelSelection: nextSelection,
    });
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

  const setProject = (project: EnvironmentProject) => {
    carryDraftContentTo(project);
    updateFlow({
      environmentId: project.environmentId,
      projectKey: scopedProjectKey(project.environmentId, project.id),
    });
  };

  const selectEnvironment = (environmentId: EnvironmentId) => {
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
    clearNewTaskFleetMachineOptions();
  };

  const openScratch = useAtomCommand(projectEnvironment.openScratch, { reportFailure: false });
  const readFleetOptions = useAtomCommand(readMachineNewThreadOptionsCommand, {
    reportFailure: false,
  });
  const setSwitchingToEnvironmentId = (switchingToEnvironmentId: EnvironmentId | null) =>
    updateFlow({ switchingToEnvironmentId });
  const { request: latestSwitchRef } = useMemo(
    () => ({ flowKey, request: React.createRef<object | null>() }),
    [flowKey],
  );
  /**
   * Opens a fleet machine for the new thread: loads its projects and models through the paired host that relays it,
   * then selects its project of the draft's repository, else its first project and asks for a choice.
   */
  const switchToFleetMachine = async (
    target: NewTaskFleetMachine,
  ): Promise<NewTaskFleetSwitchOutcome> => {
    if (target.environmentId === selectedEnvironmentId) {
      latestSwitchRef.current = null;
      setSwitchingToEnvironmentId(null);
      return "switched";
    }
    if (!newTaskFleetMachineSelectable(target.status)) return "failed";
    const request = {};
    latestSwitchRef.current = request;
    setSwitchingToEnvironmentId(target.environmentId);
    const result = await readFleetOptions({
      environmentId: target.transportEnvironmentId,
      input: { machine: target.machine },
    });
    if (latestSwitchRef.current !== request) return "failed";
    latestSwitchRef.current = null;
    setSwitchingToEnvironmentId(null);
    if (result._tag !== "Success") {
      if (!isAtomCommandInterrupted(result)) {
        const error = squashAtomCommandFailure(result);
        Dialog.alert(
          gt("Could not open {machine}", { machine: target.label }),
          error instanceof Error && error.message.trim().length > 0
            ? error.message
            : gt("{machine} did not answer. Try again.", { machine: target.label }),
        );
      }
      return "failed";
    }
    const machineProjects = newTaskFleetMachineProjectsFrom(
      target.environmentId,
      result.value.projects,
    );
    if (machineProjects.length === 0) {
      Dialog.alert(
        gt("{machine} has no projects yet", { machine: target.label }),
        gt(
          "Add a project on {machine} from GOAT on a computer, or pair this phone with {machine}, then start the thread here.",
          { machine: target.label },
        ),
      );
      return "failed";
    }
    clearNewTaskFleetMachineOptions();
    setNewTaskFleetMachineOptions(target.environmentId, {
      projects: machineProjects,
      providers: result.value.providers,
      addProject: result.value.addProject,
    });
    const match = findEnvironmentProjectMatch(machineProjects, selectedProject);
    const project = match ?? machineProjects[0]!;
    carryDraftContentTo(project, {
      keepPullRequestWorkspace: match !== null && isSameRepository(match, selectedProject),
    });
    updateFlow({
      environmentId: target.environmentId,
      projectKey: scopedProjectKey(project.environmentId, project.id),
    });
    return match !== null ? "switched" : "chooseProject";
  };
  const switchEnvironment = async (environmentId: EnvironmentId): Promise<boolean> => {
    const fleetMachine = fleetMachines.find((machine) => machine.environmentId === environmentId);
    if (fleetMachine !== undefined) {
      return (await switchToFleetMachine(fleetMachine)) !== "failed";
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

  /**
   * The start of a new thread on the fleet machine New Thread targets, sent through the paired host that relays it.
   * Its thread id names that machine ('goat2-remote:<node>:<id>'), which makes the session send start_thread with it.
   * The machine keeps its own checkout: Local runs there as it is (no checkout without a thread there, as the desktop's
   * Run on), an existing worktree runs in that worktree, and a new worktree starts from the chosen base.
   */
  const buildFleetThreadStart = (metadata: TurnCommandMetadata): NewTaskFleetThreadStart | null => {
    if (fleetTarget === null || !selectedProject || !selectedProjectDraftKey) {
      return null;
    }
    const draft = getComposerDraftSnapshot(selectedProjectDraftKey);
    const text = draft.text.trim();
    const modelSelection =
      resolveSelectableModelSelection(
        selectedEnvironmentServerConfig,
        draft.modelSelection ?? null,
        selectedProject.id,
      ) ?? selectedModel;
    if (text.length === 0 || !modelSelection) {
      return null;
    }
    const workspaceSelection = resolveWorkspaceSelection(draft.workspaceSelection);
    const mode = workspaceSelection.mode;
    const worktreePath = mode === "worktree" ? null : (workspaceSelection.worktreePath ?? null);
    const threadId = ThreadId.make(
      encodeRemoteMachineThreadId(fleetTarget.machine.nodeId, metadata.threadId),
    );
    return {
      transportEnvironmentId: fleetTarget.transportEnvironmentId,
      machineLabel: fleetTarget.label,
      threadId,
      attachmentCount: draft.attachments.length,
      input: buildProjectThreadStartTurnInput({
        projectId: selectedProject.id,
        projectCwd: selectedProject.workspaceRoot,
        threadId,
        commandId: metadata.commandId,
        messageId: metadata.messageId,
        createdAt: metadata.createdAt,
        text,
        ...(draft.context ? { context: draft.context } : {}),
        uploadedAttachments: [],
        modelSelection,
        runtimeMode: draft.runtimeMode ?? defaultRuntimeMode,
        interactionMode: resolveProviderInteractionMode(
          selectedEnvironmentServerConfig?.providers.find(
            (candidate) => candidate.instanceId === modelSelection.instanceId,
          ),
          draft.interactionMode,
        ),
        workspaceMode: mode,
        branch: mode === "worktree" || worktreePath !== null ? workspaceSelection.branch : null,
        worktreePath,
        startFromOrigin: (workspaceSelection.startFromOrigin ?? startFromOrigin) === true,
        worktreeBranchName: queuedWorktreeBranchName(metadata.commandId),
      }),
    };
  };

  const finishEditingPendingTask = () => {
    const editing = editingPendingTaskRef.current;
    editingPendingTaskRef.current = null;
    if (editing) {
      if (activeEditingMessageId === editing.messageId) {
        activeEditingMessageId = null;
      }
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
  const scratchEnvironments = connectedEnvironments.filter(
    (environment) =>
      availableScratchWorkspaceRoot(
        environment.connectionState,
        serverConfigs.get(environment.environmentId),
      ) !== null,
  );

  const selectedRepositoryKey = selectedProject?.repositoryIdentity
    ? repositoryGroupingKeyOf(selectedProject.repositoryIdentity)
    : null;
  const selectedWorkspaceBasename = selectedProject
    ? workspaceFolderName(selectedProject.workspaceRoot)
    : null;
  const selectedProjectTitle = selectedProject?.title ?? null;
  const environments = (() => {
    if (isScratchDraft) {
      return scratchEnvironments.map((environment): NewTaskEnvironmentOption => ({
        environmentId: environment.environmentId,
        environmentLabel: environment.environmentLabel,
      }));
    }
    const seen = new Set<EnvironmentId>();
    const result: Array<NewTaskEnvironmentOption> = [];
    const hostsSelectedRepository = (project: EnvironmentProject) => {
      // A fleet machine's project may be in a repository no paired machine has: every paired machine stays a way back.
      if (
        fleetTarget !== null ||
        (selectedRepositoryKey === null && selectedWorkspaceBasename === null)
      ) {
        return true;
      }
      const projectKey = project.repositoryIdentity
        ? repositoryGroupingKeyOf(project.repositoryIdentity)
        : null;
      if (selectedRepositoryKey !== null && projectKey !== null) {
        return projectKey === selectedRepositoryKey;
      }
      return (
        (selectedWorkspaceBasename !== null &&
          workspaceFolderName(project.workspaceRoot) === selectedWorkspaceBasename) ||
        (selectedProjectTitle !== null && project.title === selectedProjectTitle)
      );
    };
    for (const project of projects) {
      if (!hostsSelectedRepository(project)) {
        continue;
      }
      if (seen.has(project.environmentId)) {
        continue;
      }
      const environment = savedConnectionsById[project.environmentId];
      if (!environment) {
        continue;
      }
      seen.add(project.environmentId);
      result.push({
        environmentId: project.environmentId,
        environmentLabel: environment.environmentLabel,
      });
    }
    // Then every machine of the paired hosts' fleets, whatever projects it has (they load when it is picked).
    const listed =
      fleetTarget !== null &&
      !fleetMachines.some((machine) => machine.environmentId === fleetTarget.environmentId)
        ? [...fleetMachines, fleetTarget]
        : fleetMachines;
    for (const machine of listed) {
      result.push({
        environmentId: machine.environmentId,
        environmentLabel: machine.label,
        fleet: machine,
      });
    }
    return result;
  })();

  const value = {
    activeNewTask,
    projectScopes,
    selectedEnvironmentId,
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
    selectEnvironment,
    switchEnvironment,
    switchToFleetMachine: async (environmentId: EnvironmentId) => {
      const machine = fleetMachines.find((candidate) => candidate.environmentId === environmentId);
      return machine === undefined ? "failed" : switchToFleetMachine(machine);
    },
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
