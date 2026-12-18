import { rememberExecutionMachine } from "../../state/lastExecutionMachine";
import { useNewTaskProjects } from "./use-new-task-fleet";
import { mergeNewTaskStartLocations, startLocationFromRef } from "./new-task-start-locations";
import { scopedProjectKey } from "../../lib/scopedEntities";
import { DraftEnvironmentControl } from "./DraftEnvironmentControl";
import { DraftCompactContextControls } from "./DraftCompactContextControls";
import { NativeScrollEdgeEffectsContext } from "../../native/NativeScrollViewMarker";
import { DraftThreadHeader } from "./DraftThreadHeader";
import { threadHeaderAppearance } from "./thread-header-appearance";
import { NATIVE_LIQUID_GLASS_SUPPORTED } from "../../native/native-glass";
import { useComposerAttachmentActions } from "../../state/use-composer-attachment-actions";
import { useWorkspaceBackNavigation } from "../workspace/useAndroidWorkspaceNavigation";
import { submittedThreadParams } from "./thread-route-state";
import { ThreadScreenBinding, ThreadScreenFallback } from "./ThreadScreenHost";
import { draftThreadShell } from "./draft-thread-shell";
import { deriveCloudTaskState } from "@goat2/client-runtime/state/cloud-task";
import { connectionTone } from "../connection/connectionTone";
import { AppBar } from "../../components/ui/AppBar";
import { ThreadId } from "@goat2/contracts";

import * as Dialog from "../../components/ui/Dialog";
import { useAtomValue } from "@effect/atom-react";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import {
  isAtomCommandInterrupted,
  settlePromise,
  squashAtomCommandFailure,
} from "@goat2/client-runtime/state/runtime";
import {
  CommonActions,
  StackActions,
  useIsFocused,
  useNavigation,
  usePreventRemove,
} from "@react-navigation/native";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import { Platform, Pressable, View } from "react-native";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { KeyboardController, KeyboardStickyView } from "react-native-keyboard-controller";

import {
  AuthOrchestrationOperateScope,
  PROVIDER_SEND_TURN_MAX_ATTACHMENTS,
  resolveEnvironmentMachineKind,
  type EnvironmentId,
} from "@goat2/contracts";

import { ComposerEditor, type ComposerEditorHandle } from "../../components/ComposerEditor";
import { composerContextImportsAtom } from "../../state/use-composer-drafts";
import { abortComposerDraftOperations } from "../../state/composerDraftOperations";
import { composerContextSendBlockReason } from "../../lib/composerContext";
import { ComposerInlineControl } from "../../components/ComposerToolbar";

import {
  composerAttachmentUploadBlockReason,
  composerAttachmentsStillUploading,
  composerAttachmentUploadsAtom,
  prepareFleetStartAttachments,
} from "../../state/composer-attachment-uploads";

import { NewTaskWorkspaceIcon } from "./NewTaskWorkspaceIcon";
import { AppText as Text } from "../../components/ui/AppText";
import { threadContextsOutsideEnvironment } from "@goat2/shared/composerContextReferences";
import { useThreadContextHosts } from "../../lib/useThreadContextHosts";

import { makeTurnCommandMetadata } from "../../lib/commandMetadata";

import {
  clearComposerDraftContent,
  getComposerDraftSnapshot,
  mergeComposerDraftContent,
  undoComposerDraftMerge,
  scheduleUnusedComposerAttachmentCleanup,
  type ComposerDraft,
} from "../../state/use-composer-drafts";
import { useEnvironmentServerConfig } from "../../state/entities";
import { useProjectClone } from "../../state/projectClones";
import { projectEnvironment } from "../../state/projects";
import { sourceControlEnvironment } from "../../state/sourceControl";
import { useAtomCommand } from "../../state/use-atom-command";
import { ProjectCloneBanner } from "./ProjectCloneBanner";
import {
  describeUnavailableModelSelection,
  isModelSelectionUnavailable,
  resolveSelectableModelSelection,
} from "../../lib/modelOptions";
import { extractThreadOutboxConflictCode } from "../../state/thread-outbox-model";
import { enqueueThreadOutboxMessage } from "../../state/thread-outbox";
import {
  useRemoteConnections,
  useRemoteEnvironmentRuntime,
} from "../../state/use-remote-environment-registry";
import { useNewTaskFlow } from "./new-task-flow-provider";
import {
  nextEnvironmentId,
  useHardwareKeyboardCommand,
} from "../keyboard/hardwareKeyboardCommands";
import { resolveProjectThreadCreationBranch } from "./projectThreadCreationValidation";
import { useInitialNewTaskProject } from "./use-initial-new-task-project";
import { resolveDraftShareTransfer } from "./new-task-project-selection";
import { useRememberThreadProject } from "./useRememberThreadProject";
import {
  draftContextPlacement,
  newTaskModelUnavailableMessage,
  resolveNewTaskBranchLabel,
  resolveNewTaskWorkspaceLabel,
} from "./new-task-context-presentation";
import { useIncomingShare } from "../sharing/IncomingShareProvider";
import { selectIncomingShareAttachmentsForServer } from "../sharing/incoming-share-model";
import { resolveHandedIncomingShare } from "../sharing/incoming-share-presentation";
import { appAtomRegistry } from "../../state/atom-registry";
import { serverEnvironment } from "../../state/server";
import { threadEnvironment } from "../../state/threads";
import { useSafeGT } from "../../i18n/safeGT";
import { machineTransportId } from "../../lib/fleetMachineKey";
import { newTaskFleetMachineSelectable } from "./new-task-fleet-machines";
import { readEnvironmentScope, useEnvironmentScope } from "../../state/session";
// A draft has no thread projection yet, so it never carries cloud follow-up limits.
const DRAFT_CLOUD_STATE = deriveCloudTaskState(null);
export function NewTaskDraftScreen(props: {
  readonly flowKey?: string;
  readonly primaryHost?: EnvironmentId | null;
  readonly machineInitialized?: boolean;
  readonly initialProjectRef?: {
    readonly environmentId?: string;
    readonly projectId?: string;
    readonly branch?: string | null;
    readonly worktreePath?: string | null;
    readonly cloning?: boolean;
  };
  readonly pendingTaskId?: string;
  readonly draftId?: string;
  readonly incomingShareId?: string;
}) {
  const [creationMetadata, setCreationMetadata] = useState(makeTurnCommandMetadata);
  const loadedProjects = useNewTaskProjects();
  const initialLocation =
    props.initialProjectRef?.environmentId && props.initialProjectRef.projectId
      ? startLocationFromRef({
          environmentId: props.initialProjectRef.environmentId,
          projectId: props.initialProjectRef.projectId,
        })
      : null;
  const projects = initialLocation
    ? mergeNewTaskStartLocations(loadedProjects, [initialLocation])
    : loadedProjects;
  const flow = useNewTaskFlow();
  const servesRoute = props.flowKey === flow.flowKey;
  const navigation = useNavigation();
  const isFocused = useIsFocused();
  const goBack = useWorkspaceBackNavigation();
  const {
    consumeShare,
    getShare,
    isLoading: isIncomingShareInboxLoading,
    pendingShare,
    releaseShareReservation,
    reserveShare,
  } = useIncomingShare();
  const { projectScopes, selectedProject, selectedProjectKey } = flow;
  const gt = useSafeGT();
  const { fleetTarget } = flow;
  // A fleet machine's draft talks to the paired host that relays it: that host's connection and scopes apply.
  const transportEnvironmentId = selectedProject
    ? machineTransportId(selectedProject.environmentId)
    : null;
  const verifiedThreadHosts = useThreadContextHosts(
    fleetTarget === null ? (selectedProject?.environmentId ?? null) : null,
  );
  useRememberThreadProject(
    servesRoute &&
      selectedProject &&
      selectedProjectKey === scopedProjectKey(selectedProject.environmentId, selectedProject.id)
      ? selectedProject
      : null,
  );
  const selectedProjectLabel = (() => {
    if (!selectedProject) return null;
    const scope = projectScopes.find((candidate) =>
      candidate.projectRefs.some(
        (ref) =>
          ref.environmentId === selectedProject.environmentId &&
          ref.projectId === selectedProject.id,
      ),
    );
    return scope?.title ?? selectedProject.title;
  })();
  const { onReconnectEnvironment } = useRemoteConnections();
  const environmentRuntime = useRemoteEnvironmentRuntime(transportEnvironmentId);
  const connectionState = environmentRuntime?.connectionState ?? "offline";
  const pairedEnvironmentServerConfig = useEnvironmentServerConfig(
    fleetTarget === null ? (selectedProject?.environmentId ?? null) : null,
  );
  const selectedEnvironmentServerConfig =
    fleetTarget === null ? pairedEnvironmentServerConfig : flow.environmentServerConfig;
  const environmentConnected = connectionState === "connected";
  const canOperate = useEnvironmentScope(transportEnvironmentId, AuthOrchestrationOperateScope);
  const projectCloneState = useProjectClone(
    selectedProject && fleetTarget === null
      ? { environmentId: selectedProject.environmentId, projectId: selectedProject.id }
      : null,
  );
  const projectClone = projectCloneState === "pending" ? null : projectCloneState;
  const awaitingKnownClone =
    projectCloneState === "pending" &&
    props.initialProjectRef?.cloning === true &&
    selectedProject !== null &&
    selectedProject.id === props.initialProjectRef.projectId &&
    selectedProject.environmentId === props.initialProjectRef.environmentId;
  const cloneBlocksStart =
    awaitingKnownClone || (projectClone !== null && projectClone.phase !== "done");
  const cancelProjectClone = useAtomCommand(sourceControlEnvironment.cancelProjectClone, {
    reportFailure: false,
  });
  const retryProjectClone = useAtomCommand(sourceControlEnvironment.retryProjectClone, {
    reportFailure: false,
  });
  const runCloneAction = async (
    title: string,
    action: () => Promise<AsyncResult.AsyncResult<unknown, unknown>>,
  ) => {
    const result = await action();
    if (AsyncResult.isFailure(result)) {
      const error = Cause.squash(result.cause);
      Dialog.alert(title, error instanceof Error ? error.message : gt("An error occurred."));
    }
  };
  const deleteProject = useAtomCommand(projectEnvironment.delete, { reportFailure: false });
  const startFleetThread = useAtomCommand(threadEnvironment.startTurn, { reportFailure: false });
  const removeClonedProject = async () => {
    if (!selectedProject) return;
    const removed = selectedProject;
    const result = await deleteProject({
      environmentId: removed.environmentId,
      input: { projectId: removed.id },
    });
    if (AsyncResult.isFailure(result)) {
      const error = Cause.squash(result.cause);
      Dialog.alert(
        gt("Failed to remove project"),
        error instanceof Error ? error.message : gt("An error occurred."),
      );
      return;
    }
    if (flow.getSelectedProjectKey() === scopedProjectKey(removed.environmentId, removed.id)) {
      navigation.dispatch(StackActions.replace("Home"));
    }
  };
  const uploadStates = useAtomValue(composerAttachmentUploadsAtom);
  const uploadEnvironmentId = selectedProject ? machineTransportId(selectedProject.environmentId) : null;
  const attachmentBlockReason = uploadEnvironmentId
    ? composerAttachmentUploadBlockReason({
        environmentId: uploadEnvironmentId,
        attachments: flow.attachments,
        connected: environmentConnected,
        serverConfig: selectedEnvironmentServerConfig,
        states: uploadStates,
      })
    : null;
  const attachmentsUploading =
    environmentConnected &&
    uploadEnvironmentId !== null &&
    composerAttachmentsStillUploading({
      environmentId: uploadEnvironmentId,
      attachments: flow.attachments,
      serverConfig: selectedEnvironmentServerConfig,
      states: uploadStates,
    });
  const queuesInsteadOfStarting = !environmentConnected || attachmentsUploading;
  const promptInputRef = useRef<ComposerEditorHandle>(null);
  const loadedBranchesProjectKeyRef = useRef<string | null>(null);
  const [importingShareKey, setImportingShareKey] = useState<string | null>(null);
  const [isCancellingShareImport, setIsCancellingShareImport] = useState(false);
  const [cancelledIncomingShareId, setCancelledIncomingShareId] = useState<string | null>(null);
  const [isReturningToProjectPicker, setIsReturningToProjectPicker] = useState(false);
  const [shareImportAttempt, setShareImportAttempt] = useState(0);
  const startedShareImportKeyRef = useRef<string | null>(null);
  const cancellingShareImportKeyRef = useRef<string | null>(null);
  const shareImportDraftMergeRef = useRef(
    new Map<string, { before: ComposerDraft; merged: ComposerDraft }>(),
  );
  const activeShareImportTokenRef = useRef<symbol | null>(null);
  const shareImportMountedRef = useRef(true);
  const routeIncomingShare = props.incomingShareId ? getShare(props.incomingShareId) : null;
  const handedIncomingShare = resolveHandedIncomingShare({
    isFocused,
    servesRoute,
    submitting: flow.submitting,
    routeShareId: props.incomingShareId,
    hasRouteSharePending: routeIncomingShare !== null,
    cancelledShareId: cancelledIncomingShareId,
    pendingShare,
  });
  const activeIncomingShareId = handedIncomingShare?.id ?? props.incomingShareId;
  const incomingShare = handedIncomingShare ?? routeIncomingShare;
  const isHandedIncomingShare = handedIncomingShare !== null;
  // The share import resumes after awaits; this reads the screen's current
  // draft and share at that point without re-running the import effect.
  const isCurrentShareImport = useEffectEvent(
    (draftKey: string, shareId: string) =>
      servesRoute && flow.draftKey === draftKey && activeIncomingShareId === shareId,
  );
  const isImportingShare = importingShareKey !== null;
  const alertedUnavailableIncomingShareIdRef = useRef<string | null>(null);
  // Remember consumed shares locally: send clears the receipt before navigation and can trigger a missing-content render.
  const [consumedIncomingShareId, setConsumedIncomingShareId] = useState<string | null>(null);
  const requestedInitialProjectAvailable = Boolean(
    props.initialProjectRef?.environmentId &&
    props.initialProjectRef.projectId &&
    projects.some(
      (project) =>
        project.environmentId === props.initialProjectRef?.environmentId &&
        project.id === props.initialProjectRef?.projectId,
    ),
  );
  // A route naming a draft that is gone, or whose project is gone, also
  // returns to the picker; a draft that survives goes along with it.
  const unopenableRouteDraftKind =
    props.draftId !== undefined && flow.unopenableRouteDraft?.draftId === props.draftId
      ? flow.unopenableRouteDraft.kind
      : null;
  const pickerDraftId = unopenableRouteDraftKind === "pickProject" ? props.draftId : undefined;
  const isProjectPickerReturnActive =
    servesRoute &&
    ((isReturningToProjectPicker && !requestedInitialProjectAvailable) ||
      unopenableRouteDraftKind !== null);
  const isIncomingShareAwaitingServerConfig = Boolean(
    incomingShare?.attachments.some((attachment) => attachment.type === "file") &&
    selectedEnvironmentServerConfig === null,
  );
  const { project: incomingShareProject, isPending: isIncomingShareTransferPending } =
    resolveDraftShareTransfer({
      selectedProjectKey,
      selectedProject,
      // The route's share was prepared for the draft's initial project; a handed share joins whichever project is selected.
      initialProjectRef: isHandedIncomingShare ? undefined : props.initialProjectRef,
      hasPendingShare: Boolean(incomingShare && cancelledIncomingShareId !== activeIncomingShareId),
      awaitingServerConfig: isIncomingShareAwaitingServerConfig,
      isImportingShare,
    });
  const contextImports = useAtomValue(composerContextImportsAtom);
  const isImportingContext = flow.draftKey ? contextImports[flow.draftKey] === true : false;
  const isComposerInteractionLocked =
    isIncomingShareTransferPending || flow.submitting || isImportingContext;
  const { environments, selectedEnvironmentId, switchEnvironment, switchingToEnvironmentId } = flow;
  // An offline or switched-off fleet machine is listed for its status but cannot be cycled to.
  const cyclableEnvironments = environments.filter(
    (environment) =>
      environment.fleet === undefined || newTaskFleetMachineSelectable(environment.fleet.status),
  );
  // A fleet machine that only asked for a project choice leaves the draft where it is; the next press moves past it.
  const cycleAnchorRef = useRef<{
    readonly selected: EnvironmentId | null;
    readonly anchor: EnvironmentId;
  } | null>(null);
  const cycleEnvironment = () => {
    if (isComposerInteractionLocked) return true;
    const anchor =
      cycleAnchorRef.current?.selected === selectedEnvironmentId ? cycleAnchorRef.current.anchor : null;
    cycleAnchorRef.current = null;
    const next = nextEnvironmentId(
      cyclableEnvironments,
      switchingToEnvironmentId ?? anchor ?? selectedEnvironmentId,
    );
    if (next === null) return true;
    if (environments.some((environment) => environment.environmentId === next && environment.fleet)) {
      // Without its copy of the draft's project the draft stays; the person picks one of that machine's projects.
      void flow.switchToFleetMachine(next).then((outcome) => {
        if (outcome !== "chooseProject") return;
        cycleAnchorRef.current = { selected: selectedEnvironmentId, anchor: next };
        navigation.navigate("NewTaskProject", { machine: String(next) });
      });
    } else void switchEnvironment(next);
    return true;
  };
  const cycleEnvironmentCommands =
    cyclableEnvironments.length > 1 ? (["cycleHost"] as const) : [];
  useHardwareKeyboardCommand(cycleEnvironmentCommands, cycleEnvironment);
  const preventRemove =
    (isIncomingShareTransferPending && !isProjectPickerReturnActive) ||
    isCancellingShareImport ||
    flow.submitting;
  usePreventRemove(preventRemove, () => undefined);
  const hasImportedIncomingShare = Boolean(
    activeIncomingShareId &&
    (consumedIncomingShareId === activeIncomingShareId ||
      (flow.draftKey &&
        getComposerDraftSnapshot(flow.draftKey).importedShareIds?.includes(activeIncomingShareId))),
  );
  const isIncomingShareUnavailable = Boolean(
    props.incomingShareId &&
    !isHandedIncomingShare &&
    !isIncomingShareInboxLoading &&
    !incomingShare &&
    !hasImportedIncomingShare,
  );
  const isIncomingShareReady =
    !activeIncomingShareId ||
    (hasImportedIncomingShare && !incomingShare) ||
    isIncomingShareUnavailable;
  useEffect(() => {
    if (props.incomingShareId && cancelledIncomingShareId === props.incomingShareId) {
      navigation.goBack();
    }
  }, [cancelledIncomingShareId, navigation, props.incomingShareId]);
  // A new object on each flow render; the effect only needs to know whether it is set.
  const routeDraftOpenable = flow.unopenableRouteDraft === null;
  useEffect(() => {
    if (!isProjectPickerReturnActive) {
      return;
    }
    if (requestedInitialProjectAvailable && routeDraftOpenable) {
      // oxlint-disable-next-line react/set-state-in-effect -- Ends the return-to-picker flow once the requested project arrives from the catalog.
      setIsReturningToProjectPicker(false);
      return;
    }
    // Wait for usePreventRemove to disable before replacing, or the transfer guard swallows the fallback.
    const frame = requestAnimationFrame(() => {
      navigation.dispatch(
        StackActions.replace("NewTaskProject", {
          incomingShareId: props.incomingShareId,
          draftId: pickerDraftId,
        }),
      );
    });
    return () => cancelAnimationFrame(frame);
  }, [
    isProjectPickerReturnActive,
    navigation,
    pickerDraftId,
    props.incomingShareId,
    requestedInitialProjectAvailable,
    routeDraftOpenable,
  ]);
  useEffect(() => {
    if (!shareImportMountedRef.current) {
      startedShareImportKeyRef.current = null;
    }
    shareImportMountedRef.current = true;
    return () => {
      shareImportMountedRef.current = false;
      activeShareImportTokenRef.current = null;
      cancellingShareImportKeyRef.current = null;
    };
  }, []);

  const { beginEditingPendingTask, cancelEditingPendingTask, editingPendingTask } = flow;
  const attemptedPendingTaskIdRef = useRef<string | null>(null);
  useEffect(() => {
    if (
      !servesRoute ||
      !props.pendingTaskId ||
      editingPendingTask?.messageId === props.pendingTaskId
    ) {
      return;
    }
    if (attemptedPendingTaskIdRef.current === props.pendingTaskId) {
      return;
    }
    attemptedPendingTaskIdRef.current = props.pendingTaskId;
    if (!beginEditingPendingTask(props.pendingTaskId)) {
      navigation.dispatch(CommonActions.navigate("NewTaskProject"));
    }
  }, [
    servesRoute,
    beginEditingPendingTask,
    editingPendingTask?.messageId,
    navigation,
    props.pendingTaskId,
  ]);

  useEffect(() => {
    if (!servesRoute || !props.pendingTaskId) return;
    return () => {
      attemptedPendingTaskIdRef.current = null;
      cancelEditingPendingTask();
    };
  }, [props.pendingTaskId, servesRoute, cancelEditingPendingTask]);

  useInitialNewTaskProject({
    ...props,
    flow,
    servesRoute: servesRoute && !props.machineInitialized,
    projects,
    onMissingProject: setIsReturningToProjectPicker,
  });

  const { loadBranches } = flow;
  useEffect(() => {
    if (!selectedProject) {
      loadedBranchesProjectKeyRef.current = null;
      return;
    }
    const projectKey = `${selectedProject.environmentId}:${selectedProject.id}`;
    if (loadedBranchesProjectKeyRef.current === projectKey) {
      return;
    }
    loadedBranchesProjectKeyRef.current = projectKey;
    loadBranches();
  }, [loadBranches, selectedProject]);

  useEffect(() => {
    if (!servesRoute) return;
    const shareId = activeIncomingShareId;
    const draftKey = flow.draftKey;
    const destinationProject = incomingShareProject;
    if (!shareId || !draftKey || !destinationProject || cancelledIncomingShareId === shareId) {
      return;
    }
    const importKey = `${shareId}:${draftKey}`;
    if (
      startedShareImportKeyRef.current === importKey ||
      cancellingShareImportKeyRef.current === importKey
    ) {
      return;
    }

    if (!incomingShare) {
      if (isIncomingShareUnavailable && alertedUnavailableIncomingShareIdRef.current !== shareId) {
        alertedUnavailableIncomingShareIdRef.current = shareId;
        Dialog.alert(
          gt("Shared content unavailable"),
          gt("The shared content is no longer in the inbox. You can continue editing this task draft."),
        );
      }
      return;
    }

    if (
      incomingShare.attachments.some((attachment) => attachment.type === "file") &&
      selectedEnvironmentServerConfig === null
    ) {
      return;
    }

    if (alertedUnavailableIncomingShareIdRef.current === shareId) {
      alertedUnavailableIncomingShareIdRef.current = null;
    }
    startedShareImportKeyRef.current = importKey;
    const importToken = Symbol(importKey);
    let didReserveShare = false;
    let didConsumeShare = false;
    activeShareImportTokenRef.current = importToken;
    // oxlint-disable-next-line react/set-state-in-effect -- Publishes the share import started by this effect before its async work runs.
    setImportingShareKey(importKey);
    void (async () => {
      await reserveShare(shareId, {
        environmentId: String(destinationProject.environmentId),
        projectId: String(destinationProject.id),
      });
      didReserveShare = true;
      if (
        !shareImportMountedRef.current ||
        activeShareImportTokenRef.current !== importToken ||
        !isCurrentShareImport(draftKey, shareId)
      ) {
        return;
      }
      const selectedAttachments = selectIncomingShareAttachmentsForServer({
        attachments: incomingShare.attachments,
        serverConfig: appAtomRegistry.get(
          serverEnvironment.configValueAtom(destinationProject.environmentId),
        ),
      });
      if (selectedAttachments.status === "pending") {
        throw new Error(gt("Server attachment support is still loading."));
      }
      const { skippedAttachmentCount } = await mergeComposerDraftContent(
        draftKey,
        {
          text: incomingShare.text,
          attachments: selectedAttachments.attachments,
          sourceShareId: shareId,
        },
        {
          onMerge: (before, merged) => {
            if (!shareImportDraftMergeRef.current.has(importKey)) {
              shareImportDraftMergeRef.current.set(importKey, { before, merged });
            }
          },
        },
      );
      if (
        !shareImportMountedRef.current ||
        activeShareImportTokenRef.current !== importToken ||
        !isCurrentShareImport(draftKey, shareId)
      ) {
        // Durable reservations resume interrupted transfers only in this project, avoiding duplicate draft copies.
        return;
      }
      await consumeShare(shareId);
      didConsumeShare = true;
      setConsumedIncomingShareId(shareId);
      // Release skipped files after consumption even on unmount; sweeping re-checks new owners.
      const retainedAttachmentIds = new Set(
        getComposerDraftSnapshot(draftKey).attachments.map((attachment) => attachment.id),
      );
      scheduleUnusedComposerAttachmentCleanup(
        incomingShare.attachments.filter((attachment) => !retainedAttachmentIds.has(attachment.id)),
      );
      if (!shareImportMountedRef.current || activeShareImportTokenRef.current !== importToken) {
        return;
      }
      const warnings = [...incomingShare.warnings, ...selectedAttachments.warnings];
      if (skippedAttachmentCount > 0) {
        warnings.push(
          gt(
            "{count, plural, one {# shared file was} other {# shared files were}} skipped because this draft reached the attachment limit.",
            { count: skippedAttachmentCount },
          ),
        );
      }
      if (warnings.length > 0) {
        Dialog.alert(gt("Some shared content was skipped"), warnings.join("\n"));
      }
      shareImportDraftMergeRef.current.delete(importKey);
    })()
      .catch((error) => {
        if (!shareImportMountedRef.current || activeShareImportTokenRef.current !== importToken) {
          return;
        }
        Dialog.alert(
          gt("Could not import shared content"),
          error instanceof Error ? error.message : gt("The shared content could not be saved."),
          [
            {
              text: gt("Cancel import"),
              style: "cancel",
              onPress: () => {
                const cancelImport = async (): Promise<void> => {
                  if (!shareImportMountedRef.current) {
                    return;
                  }
                  // Latch before restoring: atom publication can re-run import before React commits cancellation.
                  cancellingShareImportKeyRef.current = importKey;
                  setIsCancellingShareImport(true);
                  try {
                    const merge = shareImportDraftMergeRef.current.get(importKey);
                    if (merge) {
                      // Sweep restored attachments only after inbox consumption; unconsumed inbox entries still own them.
                      const mergedAttachments = merge.merged.attachments;
                      await undoComposerDraftMerge(draftKey, merge.before, merge.merged);
                      if (didConsumeShare) {
                        scheduleUnusedComposerAttachmentCleanup(mergedAttachments);
                      }
                    }
                    if (didReserveShare) {
                      await releaseShareReservation(shareId, {
                        environmentId: String(destinationProject.environmentId),
                        projectId: String(destinationProject.id),
                      });
                    }
                    shareImportDraftMergeRef.current.delete(importKey);
                    if (shareImportMountedRef.current) {
                      setIsCancellingShareImport(false);
                      setCancelledIncomingShareId(shareId);
                    }
                  } catch (cancelError) {
                    if (!shareImportMountedRef.current) {
                      return;
                    }
                    Dialog.alert(
                      gt("Could not cancel import"),
                      cancelError instanceof Error
                        ? cancelError.message
                        : gt("The shared content could not be restored safely."),
                      [
                        {
                          text: gt("Retry import"),
                          onPress: () => {
                            cancellingShareImportKeyRef.current = null;
                            setIsCancellingShareImport(false);
                            setShareImportAttempt((attempt) => attempt + 1);
                          },
                        },
                        {
                          text: gt("Retry cancel"),
                          onPress: () => void cancelImport(),
                        },
                      ],
                      { cancelable: false },
                    );
                  }
                };
                void cancelImport();
              },
            },
            {
              text: gt("Retry"),
              onPress: () => setShareImportAttempt((attempt) => attempt + 1),
            },
          ],
          { cancelable: false },
        );
      })
      .finally(() => {
        if (startedShareImportKeyRef.current === importKey) {
          startedShareImportKeyRef.current = null;
        }
        if (shareImportMountedRef.current && activeShareImportTokenRef.current === importToken) {
          activeShareImportTokenRef.current = null;
          setImportingShareKey(null);
        }
      });
  }, [
    gt,
    servesRoute,
    incomingShareProject,
    consumeShare,
    cancelledIncomingShareId,
    flow.draftKey,
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- hasImportedIncomingShare reflects the draft store; a change re-checks whether the share still needs importing.
    hasImportedIncomingShare,
    incomingShare,
    isIncomingShareInboxLoading,
    isIncomingShareUnavailable,
    activeIncomingShareId,
    releaseShareReservation,
    reserveShare,
    selectedEnvironmentServerConfig,
    shareImportAttempt,
  ]);

  const selectedEnvironmentLabel =
    flow.environments.find(
      (environment) => environment.environmentId === flow.selectedEnvironmentId,
    )?.environmentLabel ?? gt("Environment");
  const availableCurrentBranchName =
    flow.availableBranches.find((branch) => branch.current)?.name ??
    flow.availableBranches.find((branch) => branch.isDefault)?.name ??
    null;
  const selectedBranchName = resolveProjectThreadCreationBranch({
    workspaceMode: flow.workspaceMode,
    selectedBranch:
      flow.selectedBranchName ??
      (flow.workspaceMode === "worktree" ? availableCurrentBranchName : null),
    currentCheckoutBranch: flow.currentCheckoutBranchName,
  });
  const selectedBranchLabel = resolveNewTaskBranchLabel({
    branchName: selectedBranchName,
    startFromOrigin: flow.startFromOrigin,
    workspaceMode: flow.workspaceMode,
    pullRequestReference: flow.pullRequestReference,
  });
  const workspace = resolveNewTaskWorkspaceLabel({
    workspaceMode: flow.workspaceMode,
    worktreePath: flow.selectedWorktreePath,
  });
  const workspaceLabel =
    workspace === "Local"
      ? gt("Local")
      : workspace === "Worktree"
        ? gt("Worktree")
        : gt("New worktree");
  const showBranchLoading =
    environmentConnected && flow.branchesLoading && flow.availableBranches.length === 0;

  const branchLabel = showBranchLoading
    ? gt("Loading branches...")
    : !selectedBranchName && !flow.pullRequestReference
      ? gt("Choose branch")
      : selectedBranchLabel;

  const {
    onPickDraftMedia: handlePickMedia,
    onPickDraftFiles: handlePickFiles,
    onCaptureDraftPhoto: handleCapturePhoto,
    onNativePasteImages: handleNativePasteImages,
    onNativePasteText: handleNativePasteText,
  } = useComposerAttachmentActions({
    draftKey: flow.draftKey,
    serverConfig: selectedEnvironmentServerConfig,
    locked: isComposerInteractionLocked,
  });

  async function handleStart(): Promise<import("@goat2/contracts").MessageId | null> {
    const selectedProject = flow.selectedProject;
    const draftKey = flow.draftKey;
    if (
      !selectedProject ||
      !draftKey ||
      cloneBlocksStart ||
      !isIncomingShareReady ||
      isImportingShare ||
      isComposerInteractionLocked
    ) {
      return null;
    }
    if (
      environmentConnected &&
      !readEnvironmentScope(
        machineTransportId(selectedProject.environmentId),
        AuthOrchestrationOperateScope,
      )
    ) {
      return null;
    }
    const draft = getComposerDraftSnapshot(draftKey);
    if (appAtomRegistry.get(composerContextImportsAtom)[draftKey]) return null;
    const modelSelection =
      resolveSelectableModelSelection(
        selectedEnvironmentServerConfig,
        draft.modelSelection ?? null,
        selectedProject.id,
      ) ?? flow.selectedModel;
    const workspaceSelection = flow.resolveWorkspaceSelection(draft.workspaceSelection);
    const workspaceMode = workspaceSelection.mode;
    const selectedBranchName = workspaceSelection.branch;
    const initialMessageText = draft.text.trim();

    if (
      attachmentBlockReason !== null ||
      !modelSelection ||
      (initialMessageText.length === 0 && draft.attachments.length === 0) ||
      flow.submitting ||
      (workspaceMode === "worktree" && !selectedBranchName)
    ) {
      return null;
    }
    if (
      environmentConnected &&
      isModelSelectionUnavailable(
        selectedEnvironmentServerConfig,
        modelSelection,
        selectedProject.id,
      )
    ) {
      const { title, detail } = describeUnavailableModelSelection(
        selectedEnvironmentServerConfig,
        modelSelection,
        selectedProject.id,
      );
      Dialog.alert(title, detail);
      return null;
    }
    // Recovery may retain over-cap attachments; block send before uploading a turn the server would reject.
    if (draft.attachments.length > PROVIDER_SEND_TURN_MAX_ATTACHMENTS) {
      Dialog.alert(
        gt("Too many attachments"),
        gt("Remove attachments until there are at most {limit}.", {
          limit: PROVIDER_SEND_TURN_MAX_ATTACHMENTS,
        }),
      );
      return null;
    }

    const contextBlockReason = composerContextSendBlockReason(draft.context);
    if (contextBlockReason) {
      Dialog.alert(gt("Too much context"), contextBlockReason);
      return null;
    }
    const strandedThread = threadContextsOutsideEnvironment({
      text: draft.text,
      records: draft.context?.records ?? [],
      environmentId: selectedProject.environmentId,
      verifiedHosts: verifiedThreadHosts,
    })[0];
    if (strandedThread) {
      const owner =
        flow.environments.find(
          (environment) => environment.environmentId === strandedThread.environmentId,
        )?.environmentLabel ?? gt("its machine");
      Dialog.alert(
        gt("Attached thread unavailable"),
        gt(
          '"{title}" is on another machine. Switch back to {owner} or remove it from the draft.',
          { title: strandedThread.title, owner },
        ),
      );
      return null;
    }

    if (fleetTarget !== null) {
      return startOnFleetMachine(draftKey);
    }

    const editingPendingTask = flow.editingPendingTask;

    const metadata = editingPendingTask
      ? {
          threadId: editingPendingTask.threadId,
          commandId: editingPendingTask.commandId,
          messageId: editingPendingTask.messageId,
          createdAt: editingPendingTask.createdAt,
        }
      : creationMetadata;
    const message = flow.buildPendingTaskMessage(metadata, {
      currentCheckoutBranch: queuesInsteadOfStarting ? null : flow.currentCheckoutBranchName,
    });
    if (!message) {
      return null;
    }
    // Persist locally before clearing or leaving the draft; server setup runs on the thread.
    flow.setSubmitting(true);
    const primaryHost = editingPendingTask?.creation?.primaryHost ?? props.primaryHost;
    const queued = await settlePromise(() =>
      enqueueThreadOutboxMessage(
        message.creation && primaryHost
          ? { ...message, creation: { ...message.creation, primaryHost } }
          : message,
      ),
    );
    flow.setSubmitting(false);
    if (AsyncResult.isFailure(queued)) {
      const error = squashAtomCommandFailure(queued);
      Dialog.alert(
        gt("Could not queue task"),
        error instanceof Error ? error.message : gt("The task could not be saved to the outbox."),
      );
      return null;
    }
    promptInputRef.current?.blur();
    navigation.dispatch(
      CommonActions.setParams(
        submittedThreadParams(String(message.environmentId), String(message.threadId)),
      ),
    );
    // The composer has moved to the submitted thread; a pick still converting
    // would otherwise resurrect this draft.
    abortComposerDraftOperations(draftKey);
    const draftSnapshot = getComposerDraftSnapshot(draftKey);
    if (editingPendingTask) {
      flow.finishEditingPendingTask();
    } else {
      // The queued message owns the attachments now, so the sweep is deferred
      // until the write confirms it.
      clearComposerDraftContent(draftKey, {
        clearModelSelection: true,
        clearWorkspaceSelection: true,
        deferAttachmentCleanup: true,
      });
    }
    scheduleUnusedComposerAttachmentCleanup(draftSnapshot.attachments);
    return message.messageId;
  }

  async function startOnFleetMachine(draftKey: string): Promise<import("@goat2/contracts").MessageId | null> {
    if (!fleetTarget) return null;
    const draft = getComposerDraftSnapshot(draftKey);
    const alertFailure = (machine: string, error: unknown) =>
      Dialog.alert(
        gt("Could not start the thread on {machine}", { machine }),
        error instanceof Error && error.message.trim().length > 0 ? error.message : gt("{machine} did not answer. Try again.", { machine }),
      );
    flow.setSubmitting(true);
    let uploadedAttachments: Awaited<ReturnType<typeof prepareFleetStartAttachments>> = [];
    if (draft.attachments.length > 0) {
      const uploaded = await settlePromise(() =>
        prepareFleetStartAttachments({
          environmentId: fleetTarget.transportEnvironmentId,
          draftKey,
          attachments: draft.attachments,
          supportsImageUploads: selectedEnvironmentServerConfig?.environment.capabilities.attachmentUploads !== false,
        }),
      );
      if (AsyncResult.isFailure(uploaded)) {
        flow.setSubmitting(false);
        alertFailure(fleetTarget.label, squashAtomCommandFailure(uploaded));
        return null;
      }
      uploadedAttachments = uploaded.value;
    }
    const start = flow.buildFleetThreadStart(creationMetadata, uploadedAttachments, draft);
    if (start === null) {
      flow.setSubmitting(false);
      return null;
    }
    const result = await startFleetThread({ environmentId: start.transportEnvironmentId, input: start.input });
    flow.setSubmitting(false);
    if (!AsyncResult.isSuccess(result)) {
      if (!isAtomCommandInterrupted(result)) {
        const error = squashAtomCommandFailure(result);
        // Rotate commandId on definite refusal so editing the draft (e.g. removing an oversized file) retries cleanly without idempotency_conflict.
        if (extractThreadOutboxConflictCode(error) !== "unknown_outcome") setCreationMetadata(makeTurnCommandMetadata());
        alertFailure(start.machineLabel, error);
      }
      return null;
    }
    rememberExecutionMachine(props.primaryHost ?? start.transportEnvironmentId, fleetTarget.environmentId);
    const created = "threadId" in result.value && typeof result.value.threadId === "string" ? result.value.threadId : start.threadId;
    promptInputRef.current?.blur();
    navigation.dispatch(CommonActions.setParams(submittedThreadParams(String(start.transportEnvironmentId), String(created))));
    abortComposerDraftOperations(draftKey);
    const draftSnapshot = getComposerDraftSnapshot(draftKey);
    clearComposerDraftContent(draftKey, { clearModelSelection: true, clearWorkspaceSelection: true });
    if (draftSnapshot.attachments.length > 0) scheduleUnusedComposerAttachmentCleanup(draftSnapshot.attachments);
    return start.input.message.messageId;
  }

  // Keep the current surface until the local draft selection is ready. Publishing
  // an empty loading surface here flashes between two already-cached threads.
  if (!selectedProject) return null;

  const setupBlockReason =
    isIncomingShareReady && !isImportingShare
      ? cloneBlocksStart
        ? gt("Wait for the project clone to finish.")
        : flow.submitting
          ? gt("Starting the thread…")
          : flow.workspaceMode === "worktree" && (!flow.selectedBranchName || !flow.isGitRepoKnown)
            ? gt("Choose a base branch before creating a worktree.")
            : null
      : gt("Wait for shared content to finish importing.");
  const chooseProject = () => {
    if (isComposerInteractionLocked) {
      return;
    }
    promptInputRef.current?.blur();
    void KeyboardController.dismiss({ animated: true });
    navigation.navigate("NewTaskProject", { incomingShareId: props.incomingShareId });
  };
  const openContextPicker = (routeName: "NewTaskBranch" | "NewTaskEnvironment") => {
    if (isComposerInteractionLocked) {
      return;
    }
    promptInputRef.current?.blur();
    void KeyboardController.dismiss({ animated: true });
    navigation.navigate(routeName);
  };
  const environmentControl = (
    <DraftEnvironmentControl
      connectionState={
        fleetTarget !== null && !newTaskFleetMachineSelectable(fleetTarget.status)
          ? "offline"
          : connectionState
      }
      label={selectedEnvironmentLabel}
      machineKind={resolveEnvironmentMachineKind(
        fleetTarget === null ? selectedEnvironmentServerConfig : null,
      )}
      disabled={isComposerInteractionLocked}
      onChooseEnvironment={() => openContextPicker("NewTaskEnvironment")}
    />
  );
  const hero = flow.isScratchDraft ? (
    <View className="items-center gap-2 px-6" testID="new-task-hero">
      <Text className="text-center text-2xl font-goat-medium tracking-tight text-foreground">
        {gt("What should we work on?")}
      </Text>
      <View className="flex-row flex-wrap items-center justify-center gap-x-1">
        <ComposerInlineControl
          accessibilityHint={gt("Opens the project picker")}
          accessibilityLabel={gt("No project")}
          chevronDirection="right"
          disabled={isComposerInteractionLocked}
          icon="folder"
          label={gt("No project")}
          onPress={chooseProject}
        />
        {environmentControl}
      </View>
    </View>
  ) : (
    <View className="items-center gap-6 px-6" testID="new-task-hero">
      <View className="w-full items-center gap-1.5">
        <Text className="text-center text-2xl font-goat-medium tracking-tight text-foreground">
          {gt("What should we build")}
        </Text>
        <View className="max-w-full flex-row items-center justify-center">
          <Text className="text-2xl font-goat-medium tracking-tight text-foreground">
            {gt("in")}{" "}
          </Text>
          <Pressable
            accessibilityHint={gt("Opens the project picker")}
            accessibilityLabel={selectedProjectLabel ?? selectedProject.title}
            accessibilityRole="button"
            disabled={isComposerInteractionLocked}
            onPress={chooseProject}
            className="min-w-0 max-w-[250px] border-b border-foreground-muted active:opacity-65"
          >
            <Text
              className="text-2xl font-goat-medium tracking-tight text-foreground"
              numberOfLines={1}
            >
              {selectedProjectLabel ?? selectedProject.title}
            </Text>
          </Pressable>
          <Text className="text-2xl font-goat-medium tracking-tight text-foreground">?</Text>
        </View>
      </View>

      {environmentControl}
    </View>
  );
  // The nested hero scroll view does not receive UIKit's automatic navigation inset in split columns.
  const heroViewport = (headerInset: number, bottomInset: number, viewportHeight: number) =>
    draftContextPlacement(viewportHeight) === "compact" ? null : (
      <NativeScrollEdgeEffectsContext
        value={{ top: "hidden", bottom: "hidden", left: "hidden", right: "hidden" }}
      >
        <View
          collapsable={false}
          style={{
            position: "absolute",
            top: headerInset,
            bottom: bottomInset,
            left: 0,
            right: 0,
            overflow: "hidden",
          }}
        >
          <ScrollView
            alwaysBounceVertical={false}
            className="flex-1"
            contentInsetAdjustmentBehavior="never"
            contentContainerClassName="grow items-center"
            contentContainerStyle={{ paddingVertical: 24 }}
            keyboardDismissMode={Platform.OS === "ios" ? "interactive" : "on-drag"}
            keyboardShouldPersistTaps="handled"
            showsVerticalScrollIndicator={false}
            style={{ flex: 1 }}
            testID="new-task-hero-scroll"
          >
            <View style={{ flexGrow: 1 }} />
            {hero}
            <View style={{ flexGrow: 2 }} />
          </ScrollView>
        </View>
      </NativeScrollEdgeEffectsContext>
    );

  const workspaceControls = (
    <View className="flex-row items-center gap-1 px-2">
      <ComposerInlineControl
        accessibilityHint={
          flow.workspaceMode === "local" ? gt("Switches to a new worktree") : gt("Switches to Local")
        }
        accessibilityLabel={workspaceLabel}
        disabled={isComposerInteractionLocked || !flow.isGitRepo}
        renderIcon={(size) => (
          <NewTaskWorkspaceIcon
            workspaceMode={flow.workspaceMode}
            worktreePath={flow.selectedWorktreePath}
            size={size}
          />
        )}
        label={workspaceLabel}
        maxWidth="100%"
        onPress={() => flow.setWorkspaceMode(flow.workspaceMode === "local" ? "worktree" : "local")}
        showChevron={false}
      />

      <View className="min-w-0 shrink">
        <ComposerInlineControl
          accessibilityLabel={
            showBranchLoading
              ? branchLabel
              : flow.workspaceMode === "worktree"
                ? gt("Base branch: {branch}", { branch: branchLabel })
                : gt("Branch: {branch}", { branch: branchLabel })
          }
          chevronDirection="right"
          disabled={isComposerInteractionLocked || !flow.isGitRepo}
          icon="arrow.triangle.branch"
          label={branchLabel}
          maxWidth="100%"
          onPress={() => openContextPicker("NewTaskBranch")}
        />
      </View>
    </View>
  );

  if (!flow.selectedModel) {
    return (
      <ThreadScreenFallback>
        <AppBar
          title={gt("New thread")}
          sidebar={false}
          onBack={goBack}
          options={{
            ...threadHeaderAppearance(NATIVE_LIQUID_GLASS_SUPPORTED),
            unstable_headerSubtitle: undefined,
            unstable_headerRightItems: () => [],
            unstable_headerToolbarItems: () => [],
          }}
        />
        <KeyboardStickyView pointerEvents="box-none" style={{ flex: 1 }}>
          <View pointerEvents="box-none" className="flex-1 justify-end gap-3 p-4">
            {environmentControl}
            <Text className="text-foreground-muted">
              {newTaskModelUnavailableMessage(
                environmentConnected && !!selectedEnvironmentServerConfig,
                selectedEnvironmentLabel,
              )}
            </Text>
            <ComposerEditor
              draftKey={flow.draftKey}
              value={flow.prompt}
              onChangeText={flow.setPrompt}
              placeholder={gt("Ask anything")}
              multiline
              style={{ minHeight: 64 }}
            />
          </View>
        </KeyboardStickyView>
      </ThreadScreenFallback>
    );
  }
  const draftControls = (viewportHeight: number) => (
    <View className="pb-1">
      {projectClone && projectClone.phase !== "done" && selectedProject ? (
        <View className="px-1 pb-2">
          <ProjectCloneBanner
            clone={projectClone}
            onCancel={() =>
              void runCloneAction(gt("Failed to cancel clone"), () =>
                cancelProjectClone({
                  environmentId: selectedProject.environmentId,
                  input: { projectId: selectedProject.id },
                }),
              )
            }
            onRetry={() =>
              void runCloneAction(gt("Failed to retry clone"), () =>
                retryProjectClone({
                  environmentId: selectedProject.environmentId,
                  input: { projectId: selectedProject.id },
                }),
              )
            }
            onRemove={() => void removeClonedProject()}
          />
        </View>
      ) : null}
      {draftContextPlacement(viewportHeight) === "compact" ? (
        <DraftCompactContextControls
          projectLabel={
            flow.isScratchDraft ? gt("No project") : (selectedProjectLabel ?? selectedProject.title)
          }
          disabled={isComposerInteractionLocked}
          onChooseProject={chooseProject}
          environmentControl={environmentControl}
        />
      ) : null}
      {flow.canChooseWorkspace ? workspaceControls : null}
    </View>
  );
  const thread = draftThreadShell({
    environmentId: selectedProject.environmentId,
    projectId: selectedProject.id,
    threadId: ThreadId.make(flow.editingPendingTask?.threadId ?? creationMetadata.threadId),
    modelSelection: flow.selectedModel,
    runtimeMode: flow.runtimeMode,
    interactionMode: flow.interactionMode,
    branch: flow.selectedBranchName,
    worktreePath: flow.selectedWorktreePath,
    createdAt: creationMetadata.createdAt,
  });
  return (
    <>
      <ThreadScreenBinding
        environmentId={selectedProject.environmentId}
        cloudState={DRAFT_CLOUD_STATE}
        header={
          <DraftThreadHeader thread={thread} project={selectedProject} cwd={flow.workspaceCwd} workspaceMode={flow.workspaceMode} />
        }
        draftMode={{
          content: heroViewport,
          controls: draftControls,
          editorRef: promptInputRef,
          sendBlockedReason: setupBlockReason,
          interactionLocked: isComposerInteractionLocked,
        }}
        canOperateThread={canOperate}
        selectedThread={thread}
        selectedThreadDetailRef={null}
        contentPresentation={{ kind: "ready" }}
        screenTone={connectionTone(connectionState)}
        connectionError={environmentRuntime?.connectionError ?? null}
        environmentLabel={selectedEnvironmentLabel}
        feedbackSubmissions={[]}
        onDismissFeedback={() => {}}
        selectedThreadFeed={[]}
        activityRun={null}
        activeWorkStartedAt={null}
        isCompacting={false}
        creationState={null}
        activePendingApproval={null}
        activePendingApprovals={[]}
        respondingApprovalId={null}
        activePendingUserInput={null}
        activePendingUserInputDrafts={{}}
        activePendingUserInputAnswers={null}
        respondingUserInputId={null}
        connectionStateLabel={connectionState}
        activeThreadBusy={false}
        canStopThread={false}
        queuedRunEdit={null}
        composerDraftKey={flow.draftKey}
        followUpBehavior="queue"
        canSteerActiveTurn={false}
        isSavingQueuedEdit={false}
        onCancelQueuedRunEdit={() => {}}
        onRemoveQueuedEditAttachment={() => {}}
        projectWorkspaceRoot={selectedProject.workspaceRoot}
        threadCwd={flow.workspaceCwd}
        selectedThreadQueueCount={0}
        queuedMessages={[]}
        dispatchingMessageId={null}
        serverConfig={selectedEnvironmentServerConfig}
        usesAutomaticContentInsets
        onOpenConnectionEditor={() => navigation.navigate("Connections")}
        onChangeDraftMessage={flow.setPrompt}
        onPickDraftMedia={handlePickMedia}
        onPickDraftFiles={handlePickFiles}
        onCaptureDraftPhoto={handleCapturePhoto}
        onNativePasteImages={handleNativePasteImages}
        onNativePasteText={handleNativePasteText}
        onRemoveDraftImage={flow.removeAttachment}
        onStopThread={() => {}}
        onResumeQueue={null}
        onSendMessage={handleStart}
        onReconnectEnvironment={() =>
          onReconnectEnvironment(machineTransportId(selectedProject.environmentId))
        }
        canSwitchThreadProvider
        onUpdateThreadModelSelection={(selection) =>
          selection.instanceId === flow.selectedModel?.instanceId && selection.model === flow.selectedModel.model
            ? flow.setSelectedModelOptions(selection.options)
            : flow.setSelectedModelKey(`${selection.instanceId}:${selection.model}`, selection.options)
        }
        onUpdateThreadRuntimeMode={flow.setRuntimeMode}
        onUpdateThreadInteractionMode={flow.planModeEnabled ? flow.setInteractionMode : undefined}
        onRespondToApproval={async () => {}}
        onSelectUserInputOption={() => {}}
        onChangeUserInputCustomAnswer={() => {}}
        onSubmitUserInput={async () => {}}
        onDismissUserInput={async () => {}}
      />
    </>
  );
}
