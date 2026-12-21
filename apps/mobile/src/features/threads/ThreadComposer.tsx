import { mobileComposerDraftIsLocal } from "./composerLocalCommand";
import { clearMobileSession } from "../../lib/goat2SessionActions";
import { resolveModelAudioInput, resolveModelVideoInput } from "@goat2/client";
import { isRemoteMachineThread } from "../fleet/threadMachine";
import { useBoardEntry } from "../../lib/threadBoardEntry";
import { COMPOSER_ATTACHMENT_ENTERING } from "./composerVisualConstants";
export { COMPOSER_COLLAPSED_CHROME } from "./composerVisualConstants";
import { composerAttachmentUploadKey } from "../../lib/composerAttachmentUploadQueue";
import { setActiveComposerDraftText } from "../../state/queued-run-edit";
import { providerOffersPlan } from "../../state/legacy-plan-mode";
import { useSidebarWorkspaceTabs } from "../workspace/useSystemWorkspaceTabBar";
import * as Dialog from "../../components/ui/Dialog";
import { useAdaptiveWorkspaceLayout } from "../layout/AdaptiveWorkspaceLayout";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { resolveMobileLayoutTokens } from "../../lib/hostAppearance";

const DEFAULT_LAYOUT_TOKENS = resolveMobileLayoutTokens(undefined);
import { threadContextsOutsideEnvironment } from "@goat2/shared/composerContextReferences";
import { useThreadContextHosts } from "../../lib/useThreadContextHosts";
import { settlePromise, squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import { AsyncResult } from "effect/reactivity";
import { useAtomValue } from "@effect/atom-react";
import { clampFileAttachmentUploadBytes } from "@goat2/client-runtime/state/attachments";
import {
  classifyComposerPaste,
  replaceComposerTextSelection,
} from "@goat2/client";
import {
  PROVIDER_SEND_TURN_MAX_ATTACHMENTS,
  PROVIDER_SEND_TURN_MAX_INPUT_CHARS,
  RunId,
} from "@goat2/contracts";
import { threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";
import { collectProviderUsageLimits, hasProviderUsageLimits } from "@goat2/shared/usageLimits";
import { StackActions, useFocusEffect, useNavigation } from "@react-navigation/native";
import { useModelMentionOptions } from "./useModelMentionOptions";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Keyboard, Platform, View } from "react-native";
import { useCompactComposerEditor } from "./useCompactComposerEditor";
import { useComposerStopGuard } from "./useComposerStopGuard";
import { composerImageGallery } from "../../lib/composerImageGallery";
import { filePreviewGallery } from "../../lib/filePreviewGallery";
import { FilePreviewModal, type FilePreviewSource } from "../../components/FilePreviewModal";
import {
  composerAttachmentUploadBlockReason,
  composerAttachmentsStillUploading,
  composerAttachmentUploadsAtom,
} from "../../state/composer-attachment-uploads";
import Animated, { FadeOut } from "react-native-reanimated";
import { useUniwindTheme } from "../../lib/useUniwindTheme";
import { themeColorWithAlpha } from "../../lib/mobileTheme";
import { armAgentAwarenessLiveActivityForLocalWork } from "../agent-awareness/remoteRegistration";
import { scopedThreadKey } from "../../lib/scopedEntities";
import {
  getComposerDraftSnapshot,
  composerDraftsAtom,
  setComposerDraftText,
  composerContextImportsAtom,
  countComposerDraftAttachmentsAfterSelection,
  useComposerDraft,
} from "../../state/use-composer-drafts";
import { appAtomRegistry } from "../../state/atom-registry";
import type { ComposerDocumentAttachment } from "../../lib/composerContext";
import { readThreadContextUsage, useProject, useQuietThreadShells } from "../../state/entities";
import { scopeProjectRef } from "@goat2/client-runtime/environment";
import { AppText as Text } from "../../components/ui/AppText";
import { ComposerAttachmentButton } from "./ComposerAttachmentButton";
import { openMobileMediaStudio } from "../media-gen/events";
import { ComposerNotices } from "./ComposerNotices";
import {
  buildMobileComposerStatusSnapshot,
  ComposerStatusSheet,
  openMobileComposerStatusSheet,
} from "./ComposerStatusSheet";
import { ThreadOperateNotice } from "./ThreadOperateNotice";
import {
  ComposerAttachmentStrip,
  ComposerAttachmentThumbnail,
} from "../../components/ComposerAttachmentStrip";
import { VideoPreviewModal, type VideoPreviewSource } from "../../components/VideoPreviewModal";
import { ComposerSurface } from "./ComposerSurface";
import { ComposerEditor, type ComposerEditorHandle } from "../../components/ComposerEditor";
import { ThreadPromptSuggestionChip } from "./ThreadPromptSuggestionChip";
import { dismissGoat2PromptSuggestion } from "@goat2/client-runtime/goat2/prompt-suggestions";
import { fileRoutePathSegments } from "../files/filePath";
import { ComposerActionButton, ComposerToolbarRow } from "../../components/ComposerToolbar";
import { ComposerModelControl } from "../../components/ComposerModelControl";
import {
  composerStripAttachments,
  type DraftComposerFileAttachment,
} from "../../lib/composerImages";
import {
  buildModelOptions,
  groupByProvider,
  isModelSelectionUnavailable,
  serverConfigForCwd,
} from "../../lib/modelOptions";
import { useComposerTextRole } from "../settings/appearance/useScaledTextRole";
import { resolveProviderOptionDescriptors } from "../../lib/providerOptions";
import type { ActiveTurnComposerAction } from "@goat2/client-runtime/state/composer-dispatch";
import { resolveComposerSendPresentation, isComposerDeliveryDeferred } from "./composerSendPresentation";
import { machineTransportId, parseRemoteMachineKey } from "../../lib/fleetMachineKey";
import { FOLLOW_UP_ACTION_LABEL, SendActionButton } from "./SendActionButton";
import { ComposerCommandPopover, shouldShowComposerMenu } from "./ComposerCommandPopover";
import { ComposerPopoverAnchor } from "./ComposerPopoverAnchor";
import { ComposerQueuedEditAttachments } from "./ComposerQueuedEdit";
import { resolveComposerSendIntercept, useComposerCommandMenu } from "./use-composer-command-menu";
import { useComposerFork } from "./useForkThread";
import { remoteSideChatAllowed } from "./sideChatCommand";
import { useRemoteSideChatSupported } from "./useRemoteSideChatSupported";
import {
  ComposerDictationCancelAction,
  ComposerDictationDraftContent,
  ComposerDictationPrimaryAction,
  ComposerDictationStartAction,
  ComposerDictationStatus,
  ComposerDictationToolbar,
} from "../voice-input/ComposerDictationControl";
import { LivePrimaryAction } from "../../components/LivePrimaryAction";
import { viewLiveThread } from "../../state/liveCall";
import { useVoiceInputController } from "../voice-input/useVoiceInputController";
import { resolveVoiceComposerPresentation } from "../voice-input/voiceInputPresentation";
import { useSafeGT } from "../../i18n/safeGT";
import {
  rememberModelOptions,
  withRememberedModelOptions,
} from "../../state/use-model-option-memory";
import {
  type ExistingThreadSettingsRouteSession,
  useExistingThreadSettingsRoutePresentation,
} from "./ThreadSettingsSheet";
import {
  useThreadSettingsSheetPresentation,
  type NavigationWithFinishTransitioning,
} from "./use-thread-settings-sheet-presentation";
import type { ThreadComposerProps } from "./thread-composer-props";
/** Space below the composer pill, inside the bottom inset it is given. */
export const THREAD_COMPOSER_BOTTOM_GUTTER = 6;

export const ThreadComposer = function ThreadComposer(props: ThreadComposerProps) {
  const gt = useSafeGT();
  const project = useProject(scopeProjectRef(props.environmentId, props.selectedThread.projectId));
  // layoutTokens: agent layout slots; only the attach button and the voice control may be hidden.
  const { themeVariables: materialTheme, layoutTokens = DEFAULT_LAYOUT_TOKENS } = useAppearancePreferences();
  const composerPanel = materialTheme["--color-composer-panel"];
  const navigation = useNavigation();
  const foregroundColor = useUniwindTheme()["--color-foreground"];
  const bodyText = useComposerTextRole();
  const fallbackInputRef = useRef<ComposerEditorHandle>(null);
  const inputRef = props.editorRef ?? fallbackInputRef;
  const [isFocused, setIsFocused] = useState(false);
  const pendingPastedTextAttachmentCountRef = useRef(0);
  const pendingNativeImagePasteCountRef = useRef(0);
  const [pendingPastedTextAttachmentCount, setPendingPastedTextAttachmentCount] = useState(0);
  const settingsSheetPresentation = useThreadSettingsSheetPresentation({
    editorRef: inputRef,
    isEditorFocused: isFocused,
  });
  const settingsRoutePresentation = useExistingThreadSettingsRoutePresentation();
  const settingsRoutePresentedRef = useRef(false);
  const wasExpandedBeforePreviewRef = useRef(false);
  const inFlightThreadIdsRef = useRef(new Set<string>());

  const [previewFile, setPreviewFile] = useState<FilePreviewSource | null>(null);
  const [previewVideo, setPreviewVideo] = useState<VideoPreviewSource | null>(null);
  const composerOwnerKey = scopedThreadKey(props.environmentId, props.selectedThread.id);
  const composerDraftKey = props.draftKey ?? composerOwnerKey;
  const { text: draftMessage, attachments: draftAttachments } = useComposerDraft(composerDraftKey);
  const queuedEdit = props.queuedEdit ?? null;
  const hasContent =
    draftMessage.trim().length > 0 ||
    draftAttachments.length > 0 ||
    (queuedEdit?.existingAttachments.length ?? 0) > 0;
  const stop = useComposerStopGuard({
    canStop: props.canStopThread,
    runId: props.selectedThread.runtime?.activeRunId ?? null,
    owner: composerOwnerKey,
    canOperateThread: props.canOperateThread,
    onStop: props.onStopThread,
  });
  const showStopAction = !hasContent && stop.showStop && queuedEdit === null;
  const onResumeQueue = props.onResumeQueue;
  const [resumingQueue, setResumingQueue] = useState(false);
  const showResumeAction =
    !hasContent && !showStopAction && queuedEdit === null && onResumeQueue !== null;
  const handleResumeQueue = async () => {
    if (resumingQueue || onResumeQueue === null) return;
    setResumingQueue(true);
    await onResumeQueue();
    setResumingQueue(false);
  };

  const uploadEnvironmentId = machineTransportId(props.environmentId);
  const isRemoteFleetTarget = parseRemoteMachineKey(props.environmentId) !== null;
  const uploadStates = useAtomValue(composerAttachmentUploadsAtom);
  const stripAttachments = composerStripAttachments(
    draftAttachments,
    (attachment) =>
      uploadStates[composerAttachmentUploadKey(uploadEnvironmentId, attachment.id)]?.status ===
      "failed",
  );
  const attachmentsUploading =
    props.connectionState === "connected" &&
    composerAttachmentsStillUploading({
      environmentId: uploadEnvironmentId,
      attachments: draftAttachments,
      serverConfig: props.serverConfig,
      states: uploadStates,
    });
  const currentModelSelection = props.selectedThread.modelSelection;
  const modelMentions = useModelMentionOptions(props, currentModelSelection);
  const currentRuntimeMode = props.selectedThread.runtimeMode;
  const modelUnavailable =
    props.connectionState === "connected" &&
    isModelSelectionUnavailable(
      props.serverConfig,
      currentModelSelection,
      props.selectedThread.projectId,
    );
  const selectedProviderStatus = (() => {
    if (!props.serverConfig) return null;
    return (
      props.serverConfig.providers.find(
        (p) => p.instanceId === props.selectedThread.modelSelection.instanceId,
      ) ?? null
    );
  })();
  const activeVideoInput = resolveModelVideoInput(
    selectedProviderStatus?.models,
    currentModelSelection.model,
  );
  const activeAudioInput = resolveModelAudioInput(
    selectedProviderStatus?.models,
    currentModelSelection.model,
  );
  const openDraftDocument = (attachment: ComposerDocumentAttachment) => {
    Keyboard.dismiss();
    navigation.navigate("ThreadAttachment", {
      environmentId: String(props.environmentId),
      threadId: String(props.selectedThread.id),
      attachmentId: attachment.attachmentId,
      name: attachment.name,
      mimeType: attachment.mimeType,
      sizeBytes: String(attachment.sizeBytes),
      draftKey: composerDraftKey,
    });
  };
  const { onSendMessage, onChangeDraftMessage, onShowUsageLimits } = props;
  // P0 "A turn waits forever": Retry on a run the host gave up on (retry_thread).
  const retryStalledRun = useAtomCommand(threadEnvironment.retryWorkspacePreparation, "retry");
  const retryProviderWait = () => {
    const runId = props.selectedThread.source?.providerWait?.runId;
    if (!runId) return;
    void retryStalledRun({
      environmentId: props.environmentId,
      input: { threadId: props.selectedThread.id, runId: RunId.make(runId) },
    });
  };
  const verifiedThreadHosts = useThreadContextHosts(props.environmentId);
  const verifiedThreadHostsRef = useRef(verifiedThreadHosts);
  // oxlint-disable-next-line goat/react-effect-budget -- Recheck a pending asynchronous send against current routes.
  useEffect(() => {
    verifiedThreadHostsRef.current = verifiedThreadHosts;
  }, [verifiedThreadHosts]);
  const usageLimitsOffered =
    selectedProviderStatus !== null &&
    hasProviderUsageLimits(
      selectedProviderStatus.driver,
      props.serverConfig?.providers ?? [],
      props.serverConfig?.usageLimitSources ?? [],
    );
  const openUsageLimits = () => {
    const report = collectProviderUsageLimits(
      currentModelSelection.instanceId,
      props.serverConfig?.providers ?? [],
      props.serverConfig?.usageLimitSources ?? [],
      Date.now(),
      currentModelSelection.model,
    );
    onShowUsageLimits(report);
    if (!report)
      Dialog.alert("Usage limits unavailable", "This provider does not currently report limits.");
    return report !== null;
  };
  const composerFork = useComposerFork({
    thread: props.selectedThread,
    serverConfig: props.serverConfig,
    project,
    enabled: !props.isDraft && queuedEdit === null,
    canOperate: props.canOperateThread,
  });
  const sendPresentation = resolveComposerSendPresentation({
    editingQueuedMessage: queuedEdit !== null,
    running: props.activeThreadBusy,
    localCommand:
      queuedEdit === null &&
      mobileComposerDraftIsLocal(draftMessage, props, draftAttachments, composerFork),
    canSteer: props.canSteerActiveTurn,
    followUpBehavior: props.followUpBehavior,
    deliveryDeferred: isComposerDeliveryDeferred({
      isDraft: Boolean(props.isDraft),
      isRemoteMachineTarget: isRemoteFleetTarget,
      connectionState: props.connectionState,
      queueCount: props.queueCount,
      attachmentsUploading,
    }),
  });
  const sendLabel = sendPresentation.label;
  const statusScopeKey = scopedThreadKey(props.environmentId, props.selectedThread.id);
  // Not while a queued message is being edited: /board there would drop the edit instead of saving it.
  const board = useBoardEntry(props.isDraft || queuedEdit !== null ? null : statusScopeKey);
  const openStatusSheet = () => {
    const contextUsage = props.isDraft
      ? null
      : readThreadContextUsage({
          environmentId: props.environmentId,
          threadId: props.selectedThread.id,
        });
    openMobileComposerStatusSheet(
      statusScopeKey,
      buildMobileComposerStatusSnapshot({
        selectedThread: props.selectedThread,
        reportedModelSelection: props.reportedModelSelection,
        selectedProviderStatus,
        providers: props.serverConfig?.providers ?? null,
        environmentLabel: props.environmentLabel,
        connectionState: props.connectionState,
        projectCwd: props.projectCwd,
        contextUsage,
      }),
    );
  };
  const onUpdateInteractionMode = isRemoteMachineThread(props.selectedThread)
    ? undefined
    : props.onUpdateInteractionMode;
  const remoteSideChatSupported = useRemoteSideChatSupported(props.environmentId);
  const sideChatAllowed = remoteSideChatAllowed({
    remote: isRemoteMachineThread(props.selectedThread),
    threadId: props.selectedThread.id,
    remoteSideChatSupported,
  });
  const composerThreadShells = useQuietThreadShells(draftMessage.includes("@"));
  const canClearSession =
    !props.isDraft &&
    props.canOperateThread &&
    props.connectionState === "connected" &&
    queuedEdit === null;
  const runClearSession = () => {
    if (!canClearSession) return;
    void clearMobileSession({
      environmentId: props.environmentId,
      threadId: String(props.selectedThread.id),
      reason: "user_clear",
    }).then((res) => {
      if (!res.ok) {
        Dialog.alert("Could not clear the session", res.message);
      }
    });
  };
  const composerMenu = useComposerCommandMenu({
    draftMessage: draftMessage,
    ownerKey: composerDraftKey,
    environmentId: props.environmentId,
    threadShells: composerThreadShells,
    thread: props.selectedThread,
    projectCwd: props.projectCwd,
    pullRequestProjectId: props.serverConfig?.environment.capabilities.pullRequests
      ? (project?.id ?? null)
      : null,
    pullRequestRepositoryIdentity: project?.repositoryIdentity ?? null,
    selectedProviderStatus,
    serverConfig: props.serverConfig,
    hasThread: !props.isDraft,
    offersSideChat: sideChatAllowed && props.canOperateThread && queuedEdit === null,
    offersFork: composerFork.offersFork,
    reservesFork: composerFork.interceptsFork,
    offersClear: canClearSession,
    onFork: composerFork.startFork,
    onClear: runClearSession,
    onOpenBoard: board?.open,
    hasCompactableConversation: props.hasCompactableConversation,
    onChangeDraftMessage: props.onChangeDraftMessage,
    onOpenModelPicker: openSettings,
    onShowStatus: openStatusSheet,
    onUpdateInteractionMode:
      providerOffersPlan(selectedProviderStatus) ? onUpdateInteractionMode : undefined,
    offersUsageLimits: usageLimitsOffered,
    ...modelMentions,
    onUsageLimits:
      usageLimitsOffered && draftAttachments.length === 0 ? openUsageLimits : undefined,
  });
  const voiceInput = useVoiceInputController({
    ownerKey: composerDraftKey,
    environmentId: props.selectedThread.environmentId,
    providerInstanceId: currentModelSelection.instanceId,
    cwd: props.selectedThread.worktreePath ?? props.projectCwd ?? null,
    threadId: props.isDraft ? null : props.selectedThread.id,
    label: props.selectedThread.title || "Untitled thread",
    readDraftMessage: () => getComposerDraftSnapshot(composerDraftKey).text,
    subscribeToDraftChanges: (onChange) => appAtomRegistry.subscribe(composerDraftsAtom, onChange),
    selection: composerMenu.selection,
    hidden: props.hidden,
    onChangeDraftMessage: (text) => setComposerDraftText(composerDraftKey, text),
    onChangeSelection: composerMenu.onSelectionChange,
  });
  const liveTarget = {
    environmentId: props.selectedThread.environmentId,
    threadId: props.selectedThread.id,
    title: props.selectedThread.title,
  };
  const isSubmissionLocked =
    props.interactionLocked === true || queuedEdit?.saving === true || voiceInput.blocksSubmission;
  const voicePresentation = resolveVoiceComposerPresentation(
    voiceInput.state,
    voiceInput.elapsedSeconds,
    gt,
  );
  const isVoiceInputPresented = voicePresentation.statusLabel !== null;
  const isExpanded = isFocused || settingsSheetPresentation.keepsComposerExpanded;
  const { setComposerEditing } = useAdaptiveWorkspaceLayout();
  const hasSidebarTabBar = useSidebarWorkspaceTabs() === "picker";
  const [compactRowWidth, setCompactRowWidth] = useState(0);
  const compactAttachmentLimit = compactRowWidth >= 500 ? 3 : 1;
  const hasEditingAttachments =
    (queuedEdit !== null && queuedEdit.existingAttachments.length > 0) ||
    stripAttachments.length > 0;
  const compactEditor = useCompactComposerEditor(bodyText, draftMessage, {
    forceExpanded: isExpanded && hasEditingAttachments,
  });
  const showsCompactDictation = isVoiceInputPresented;
  const isToolbarVisible = isVoiceInputPresented;
  const attachmentBlockReason = composerAttachmentUploadBlockReason({
    environmentId: uploadEnvironmentId,
    attachments: draftAttachments,
    connected: props.connectionState === "connected",
    serverConfig: props.serverConfig,
    states: uploadStates,
  });
  const contextImports = useAtomValue(composerContextImportsAtom);
  const sendBlockedReason =
    (queuedEdit?.saving === true ? "Saving…" : null) ??
    props.sendBlockedReason ??
    (pendingPastedTextAttachmentCount > 0 ? "Attaching pasted text" : null) ??
    attachmentBlockReason;
  const canSend =
    (props.canOperateThread || props.connectionState !== "connected") &&
    hasContent &&
    !contextImports[composerDraftKey] &&
    !isSubmissionLocked &&
    sendBlockedReason === null &&
    !modelUnavailable;
  useEffect(() => () => setComposerEditing(false), [setComposerEditing]);
  const onPressPreview = (source: FilePreviewSource) => {
    wasExpandedBeforePreviewRef.current = isFocused;
    setPreviewVideo(null);
    setPreviewFile(
      (current) =>
        current ?? {
          ...source,
          gallery: filePreviewGallery(source, composerImageGallery(draftAttachments)),
        },
    );
  };
  const closePreview = () => {
    setPreviewFile(null);
    setPreviewVideo(null);
    if (wasExpandedBeforePreviewRef.current) {
      setTimeout(() => {
        if (navigation.isFocused()) inputRef.current?.focus();
      }, 100);
    }
  };

  const onPressVideo = (attachment: DraftComposerFileAttachment, sourceIdentifier: string) => {
    wasExpandedBeforePreviewRef.current = isFocused;
    setPreviewFile(null);
    setPreviewVideo((current) => current ?? { type: "local", attachment, sourceIdentifier });
  };

  const onEditorFocusChange = props.onEditorFocusChange;
  const handleFocus = () => {
    setIsFocused(true);
    onEditorFocusChange?.(true);
    setComposerEditing(true);
  };

  const handleBlur = () => {
    setIsFocused(false);
    composerMenu.dismiss?.();
    onEditorFocusChange?.(false);
    setComposerEditing(false);
  };
  const handleSend = async (followUp?: ActiveTurnComposerAction) => {
    if (
      isSubmissionLocked ||
      sendBlockedReason !== null ||
      pendingPastedTextAttachmentCountRef.current > 0 ||
      pendingNativeImagePasteCountRef.current > 0
    )
      return;
    const intercept = resolveComposerSendIntercept({
      text: draftMessage,
      attachmentCount: draftAttachments.length,
      usageLimitsOffered,
      inThread: composerFork.interceptsFork,
      boardOffered: board !== null,
    });
    if (intercept === "status") {
      onChangeDraftMessage("");
      openStatusSheet();
      return;
    }
    if (intercept === "board") {
      onChangeDraftMessage("");
      board?.open();
      return;
    }
    if (intercept === "usage-limits") {
      if (openUsageLimits()) onChangeDraftMessage("");
      return;
    }
    if (intercept === "fork") {
      if (composerFork.offersFork) onChangeDraftMessage("");
      composerFork.startFork();
      return;
    }
    if (intercept === "clear") {
      if (canClearSession) {
        onChangeDraftMessage("");
        runClearSession();
      }
      return;
    }
    const threadKey = scopedThreadKey(props.environmentId, props.selectedThread.id);
    if (inFlightThreadIdsRef.current.has(threadKey)) return;
    inFlightThreadIdsRef.current.add(threadKey);
    const draftAtSend = getComposerDraftSnapshot(composerDraftKey);
    if (
      threadContextsOutsideEnvironment({
        text: draftAtSend.text,
        records: draftAtSend.context?.records ?? [],
        environmentId: props.environmentId,
        verifiedHosts: verifiedThreadHosts,
      }).length > 0
    ) {
      inFlightThreadIdsRef.current.delete(threadKey);
      Dialog.alert(
        "Thread route unavailable",
        "Reconnect the environment and resolve any host name collision before sending.",
      );
      return;
    }
    const stillSendable = () => {
      const draft = getComposerDraftSnapshot(composerDraftKey);
      return (
        pendingPastedTextAttachmentCountRef.current === 0 &&
        pendingNativeImagePasteCountRef.current === 0 &&
        threadContextsOutsideEnvironment({
          text: draft.text,
          records: draft.context?.records ?? [],
          environmentId: props.environmentId,
          verifiedHosts: verifiedThreadHostsRef.current,
        }).length === 0 &&
        draft.text === draftAtSend.text &&
        draft.attachments.length === draftAtSend.attachments.length &&
        draft.attachments.every(
          (attachment, index) => attachment.id === draftAtSend.attachments[index]?.id,
        )
      );
    };
    const sent = await settlePromise(() => onSendMessage(followUp, stillSendable));
    inFlightThreadIdsRef.current.delete(threadKey);
    if (AsyncResult.isFailure(sent)) {
      console.error("[composer] send failed", squashAtomCommandFailure(sent));
      return;
    }
    if (sent.value === null) return;
    // Arm after send so preference reads and native Activity startup do not delay tap-frame feedback.
    armAgentAwarenessLiveActivityForLocalWork({
      environmentId: props.environmentId,
      threadTitle: props.selectedThread.title,
      projectTitle: props.environmentLabel ?? "GOAT",
    });
  };

  const lockedProviderInstanceId = props.canSwitchProvider
    ? undefined
    : currentModelSelection.instanceId;
  const modelOptions = buildModelOptions(
    serverConfigForCwd(props.serverConfig, props.projectCwd),
    currentModelSelection,
    lockedProviderInstanceId,
    props.selectedThread.projectId,
  );
  const threadProviderGroups = groupByProvider(modelOptions);
  const currentModelOption =
    modelOptions.find(
      (option) =>
        option.selection.instanceId === currentModelSelection.instanceId &&
        option.selection.model === currentModelSelection.model,
    ) ?? null;
  const providerOptionDescriptors = resolveProviderOptionDescriptors({
    capabilities: currentModelOption?.capabilities,
    selections: currentModelSelection.options,
  });
  const settingsRouteSession = {
    ownerId: composerOwnerKey,
    persistence: props.persistence,
    persistencePending: props.persistencePending,
    environmentId: props.environmentId,
    projectId: props.selectedThread.projectId,
    cwd: props.projectCwd,
    providerInstanceId: currentModelSelection.instanceId,
    ...(lockedProviderInstanceId ? { lockedProviderInstanceId } : {}),
    providerGroups: threadProviderGroups,
    selectedModel: currentModelSelection,
    prompt: draftMessage,
    onPromptChange: (text) => setActiveComposerDraftText(composerOwnerKey, composerDraftKey, text),
    reportedModelSelection: props.reportedModelSelection,
    onSelectModel: (option) =>
      props.onUpdateModelSelection(withRememberedModelOptions(option.selection)),
    restoreSelection: withRememberedModelOptions,
    optionDescriptors: providerOptionDescriptors,
    onUpdateOptionSelections: (options) => {
      rememberModelOptions(
        currentModelSelection.instanceId,
        currentModelSelection.model,
        options ?? [],
      );
      props.onUpdateModelSelection({ ...currentModelSelection, options });
    },
    runtimeMode: currentRuntimeMode,
    onUpdateRuntimeMode: props.onUpdateRuntimeMode,
    interactionMode: props.selectedThread.interactionMode,
    onUpdateInteractionMode,
  } satisfies ExistingThreadSettingsRouteSession;
  function openSettings() {
    settingsRoutePresentation.present(settingsRouteSession);
    settingsSheetPresentation.open();
  }

  const { present: presentSettingsRoute } = settingsRoutePresentation;
  useEffect(() => {
    if (settingsSheetPresentation.isActive) {
      presentSettingsRoute(settingsRouteSession);
    }
  }, [presentSettingsRoute, settingsRouteSession, settingsSheetPresentation.isActive]);

  useEffect(() => {
    if (!settingsSheetPresentation.isVisible || settingsRoutePresentedRef.current) {
      return;
    }

    settingsRoutePresentedRef.current = true;
    navigation.dispatch(StackActions.push("ThreadSettingsSheet"));
  }, [navigation, settingsSheetPresentation.isVisible]);

  useFocusEffect(() => {
    if (!props.hidden && !props.isDraft) {
      viewLiveThread(liveTarget, props.canOperateThread && props.connectionState === "connected" &&
        !isRemoteMachineThread(props.selectedThread) && !modelUnavailable && !props.interactionLocked);
    }
    if (!settingsRoutePresentedRef.current) {
      return;
    }

    settingsRoutePresentedRef.current = false;
    settingsSheetPresentation.onDismissed();
    settingsRoutePresentation.clear(composerOwnerKey);
  });

  useEffect(
    () =>
      // The native-stack patch exposes UIKit dismissal completion; restore the keyboard then.
      (navigation as unknown as NavigationWithFinishTransitioning).addListener(
        "finishTransitioning",
        settingsSheetPresentation.onStackTransitionsFinished,
      ),
    [navigation, settingsSheetPresentation.onStackTransitionsFinished],
  );

  const editingAttachments = hasEditingAttachments ? (
    <>
      {queuedEdit !== null && queuedEdit.existingAttachments.length > 0 ? (
        <Animated.View
          className="px-[14px] pb-2.5 pt-2"
          entering={COMPOSER_ATTACHMENT_ENTERING}
          exiting={FadeOut.duration(120)}
        >
          <ComposerQueuedEditAttachments
            environmentId={props.environmentId}
            attachments={queuedEdit.existingAttachments}
            disabled={isSubmissionLocked}
            onRemove={queuedEdit.onRemoveExistingAttachment}
          />
        </Animated.View>
      ) : null}
      {stripAttachments.length > 0 ? (
        <Animated.View
          className="px-[14px] pb-2.5 pt-2"
          entering={COMPOSER_ATTACHMENT_ENTERING}
          exiting={FadeOut.duration(120)}
        >
          <ComposerAttachmentStrip
            environmentId={props.environmentId}
            attachments={stripAttachments}
            videoInput={activeVideoInput}
            showVideoDeliveryHint={selectedProviderStatus !== null}
            audioInput={activeAudioInput}
            showAudioDeliveryHint={selectedProviderStatus !== null}
            onRemove={isSubmissionLocked ? () => undefined : props.onRemoveDraftImage}
            onPressPreview={isSubmissionLocked ? undefined : onPressPreview}
            onPressVideo={isSubmissionLocked ? undefined : onPressVideo}
            onPressDocument={
              isSubmissionLocked
                ? undefined
                : (attachment) =>
                    openDraftDocument({
                      attachmentId: attachment.id,
                      name: attachment.name,
                      mimeType: attachment.mimeType,
                      sizeBytes: attachment.sizeBytes,
                    })
            }
          />
        </Animated.View>
      ) : null}
    </>
  ) : null;

  // oxlint-disable-next-line goat/react-effect-budget -- Use the newly committed draft and its latest send guards once.
  useLayoutEffect(() => {
    if (voiceInput.takeDictatedSend?.(draftMessage) && canSend) void handleSend();
  });

  const modelControl = (
    <View className={compactEditor.isWide ? "min-w-0 shrink" : "shrink-0"}>
      <ComposerModelControl
        size={hasSidebarTabBar ? "large" : "regular"}
        modelOption={currentModelOption}
        selection={currentModelSelection}
        provider={selectedProviderStatus?.driver}
        reportedSelection={props.reportedModelSelection}
        prompt={draftMessage}
        surfaceColor={composerPanel}
        iconOnly={!compactEditor.isWide}
        onPress={openSettings}
      />
    </View>
  );

  return (
    <Animated.View
      className="px-[12px]"
      style={{
        paddingTop: 6,
        paddingBottom: (props.bottomInset ?? 0) + THREAD_COMPOSER_BOTTOM_GUTTER,
        backgroundColor:
          Platform.OS === "android" ? themeColorWithAlpha(composerPanel, 1) : undefined,
      }}
    >
      {/* Use a plain View: Reanimated Animated.View drops experimental_backgroundImage on Android. */}
      <View
        className={
          Platform.OS === "android"
            ? "hidden"
            : "absolute inset-0 bg-linear-to-b from-screen/0 via-screen/60 to-screen/90"
        }
        pointerEvents="none"
      />
      <Animated.View
        className="relative w-full self-center"
        style={{ maxWidth: props.contentMaxWidth }}
      >
        {props.draftControls}
        {isFocused &&
        !isSubmissionLocked &&
        composerMenu.trigger &&
        shouldShowComposerMenu(composerMenu) ? (
          <ComposerPopoverAnchor>
            <ComposerCommandPopover
              items={composerMenu.items}
              triggerKind={composerMenu.trigger.kind}
              query={composerMenu.trigger.query}
              isLoading={composerMenu.isLoading}
              error={composerMenu.error}
              onSelect={composerMenu.onSelect}
              onDismiss={composerMenu.dismiss}
              onRetrySearch={composerMenu.onRetrySearch}
            />
          </ComposerPopoverAnchor>
        ) : null}

        <ComposerStatusSheet scopeKey={statusScopeKey} />

        <ComposerNotices
          advisory={selectedProviderStatus?.compatibilityAdvisory}
          modelUnavailable={modelUnavailable}
          onOpenModelSettings={openSettings}
          sendBlockedReason={hasContent ? sendBlockedReason : null}
          providerWait={props.isDraft ? undefined : props.selectedThread.source?.providerWait}
          threadActivity={{ lastActivityAt: props.selectedThread.latestUserMessageAt }}
          onRetryProviderWait={
            isRemoteMachineThread(props.selectedThread) || !props.canOperateThread
              ? undefined
              : retryProviderWait
          }
        />

        {props.isDraft || queuedEdit !== null ? null : (
          <ThreadPromptSuggestionChip
            environmentId={props.environmentId}
            threadId={props.selectedThread.id}
            idle={!props.selectedThread.runtime?.activeRunId && !isSubmissionLocked}
            needsYou={
              props.selectedThread.hasPendingApprovals || props.selectedThread.hasPendingUserInput
            }
            planMode={props.selectedThread.interactionMode === "plan"}
            draftEmpty={draftMessage.length === 0}
            onFill={(text) => setComposerDraftText(composerDraftKey, text)}
          />
        )}

        <ComposerSurface
          animateLayout={false}
          style={{
            borderRadius: hasSidebarTabBar ? 31 : 27,
            borderCurve: "circular",
            overflow: "hidden",
            paddingVertical: hasSidebarTabBar ? 9 : 2,
          }}
        >
          {isExpanded ? editingAttachments : null}
          <View
            onLayout={(event) => {
              compactEditor.onRowLayout(event);
              setCompactRowWidth(event.nativeEvent.layout.width);
            }}
          >
            <ComposerDictationDraftContent
              className="flex-row items-end"
              compact
              hidden={showsCompactDictation}
            >
              {layoutTokens.hideAttach ? null : <ComposerAttachmentButton
                persistence={props.persistence}
                size={hasSidebarTabBar ? "large" : "regular"}
                disabled={isSubmissionLocked}
                supportsFiles={Boolean(
                  props.serverConfig?.environment.capabilities.fileAttachments,
                )}
                onPickMedia={props.onPickDraftMedia}
                onPickFiles={props.onPickDraftFiles}
                onTakePhoto={props.onCaptureDraftPhoto}
                onOpenMediaStudio={
                  !props.isDraft
                    ? () =>
                        openMobileMediaStudio({
                          environmentId: props.environmentId,
                        })
                    : undefined
                }
              />}
              <Animated.View
                className="min-w-0 flex-1"
                onLayout={compactEditor.onEditorLayout}
                style={[
                  {
                    minWidth: 0,
                  },
                  compactEditor.containerStyle,
                  compactEditor.isWide ? { flex: 0, width: 0 } : undefined,
                ]}
              ></Animated.View>
              {/* TalkBack orders siblings by position; outside this row the editor reads after Send. */}
              <Animated.View
                style={[
                  compactEditor.editorStyle,
                  Platform.OS === "android" && showsCompactDictation
                    ? { display: "none" }
                    : undefined,
                ]}
              >
                <ComposerEditor
                  hidden={props.hidden}
                  draftKey={composerDraftKey}
                  environmentId={props.environmentId}
                  onOpenMention={(path) => {
                    Keyboard.dismiss();
                    if (props.isDraft) {
                      navigation.navigate("NewTaskFile", {
                        environmentId: String(props.environmentId),
                        cwd: props.projectCwd ?? undefined,
                        path: fileRoutePathSegments(path),
                      });
                    } else {
                      navigation.navigate("ThreadFile", {
                        environmentId: String(props.environmentId),
                        threadId: String(props.selectedThread.id),
                        path: fileRoutePathSegments(path),
                      });
                    }
                  }}
                  onOpenAttachment={openDraftDocument}
                  chipsInert={!isExpanded}
                  onInertChipPress={() => inputRef.current?.focus()}
                  ref={inputRef}
                  multiline
                  value={draftMessage}
                  // The save uses a draft snapshot; further typing would be discarded on success.
                  readOnly={isSubmissionLocked}
                  skills={composerMenu.skills}
                  selection={composerMenu.selection}
                  onChangeText={(text) => {
                    if (isSubmissionLocked) return;
                    // Typing over the next-prompt suggestion dismisses it for its run.
                    if (text.length > 0 && !props.isDraft) {
                      dismissGoat2PromptSuggestion(
                        String(props.environmentId),
                        String(props.selectedThread.id),
                      );
                    }
                    props.onChangeDraftMessage(text);
                  }}
                  onSelectionChange={composerMenu.onSelectionChange}
                  onPasteImages={(uris) => {
                    if (isSubmissionLocked) return;
                    pendingNativeImagePasteCountRef.current += 1;
                    void props.onNativePasteImages(uris).finally(() => {
                      pendingNativeImagePasteCountRef.current -= 1;
                    });
                  }}
                  onPasteText={(paste) => {
                    if (isSubmissionLocked) return;
                    const capabilities = props.serverConfig?.environment.capabilities;
                    const advertisedMax =
                      capabilities?.attachmentUploads === true
                        ? capabilities.fileAttachments?.maxUploadBytes
                        : undefined;
                    const maxBytes =
                      advertisedMax === undefined
                        ? null
                        : clampFileAttachmentUploadBytes(advertisedMax);
                    const wouldExceedInputLimit =
                      paste.value.length -
                        Math.max(0, paste.selection.end - paste.selection.start) +
                        paste.text.length >
                      PROVIDER_SEND_TURN_MAX_INPUT_CHARS;
                    const classification = classifyComposerPaste({
                      text: paste.text,
                      wouldExceedInputLimit,
                      canAttach: true,
                    });
                    const sanitizedText = classification.sanitizedText;
                    const insertPaste = () => {
                      const insertion = replaceComposerTextSelection({
                        value: paste.value,
                        selection: paste.selection,
                        text: sanitizedText,
                      });
                      const selection = { start: insertion.cursor, end: insertion.cursor };
                      props.onChangeDraftMessage(insertion.value);
                      composerMenu.onSelectionChange(selection);
                    };
                    const canAttach =
                      maxBytes !== null &&
                      countComposerDraftAttachmentsAfterSelection(composerDraftKey, {
                        text: paste.value,
                        ...paste.selection,
                      }) < PROVIDER_SEND_TURN_MAX_ATTACHMENTS &&
                      classification.byteLength <= maxBytes;
                    if (classification.disposition === "attachment") {
                      if (canAttach) {
                        pendingPastedTextAttachmentCountRef.current += 1;
                        setPendingPastedTextAttachmentCount(
                          pendingPastedTextAttachmentCountRef.current,
                        );
                        const finishAttachment = () => {
                          pendingPastedTextAttachmentCountRef.current = Math.max(
                            0,
                            pendingPastedTextAttachmentCountRef.current - 1,
                          );
                          setPendingPastedTextAttachmentCount(
                            pendingPastedTextAttachmentCountRef.current,
                          );
                        };
                        void props
                          .onNativePasteText({ ...paste, text: sanitizedText })
                          .then(finishAttachment, finishAttachment);
                      } else if (!wouldExceedInputLimit) {
                        insertPaste();
                      } else {
                        Dialog.alert(
                          wouldExceedInputLimit
                            ? "Pasted text is too large for this message"
                            : "Could not attach pasted text",
                          wouldExceedInputLimit
                            ? "Remove some text or an attachment, then paste again."
                            : "Remove an attachment or use a smaller paste, then try again.",
                        );
                      }
                      return;
                    }
                    insertPaste();
                  }}
                  placeholder={props.placeholder}
                  onFocus={handleFocus}
                  onBlur={handleBlur}
                  onSubmit={(alternate) =>
                    void handleSend(
                      alternate && sendPresentation.alternate !== null
                        ? sendPresentation.alternate
                        : undefined,
                    )
                  }
                  submitTitle={sendPresentation.label}
                  alternateSubmitTitle={
                    sendPresentation.alternate === null
                      ? sendPresentation.label
                      : FOLLOW_UP_ACTION_LABEL[sendPresentation.alternate]
                  }
                  {...compactEditor.editorProps}
                  textStyle={{
                    ...bodyText,
                    color: foregroundColor,
                  }}
                />
              </Animated.View>
              {!isExpanded && stripAttachments.length > 0 ? (
                <View className="h-[44px] shrink-0 flex-row items-center gap-1 pl-1">
                  {stripAttachments.slice(0, compactAttachmentLimit).map((attachment) => (
                    <ComposerAttachmentThumbnail
                      environmentId={props.environmentId}
                      key={attachment.id}
                      attachment={attachment}
                      size={30}
                      borderRadius={8}
                      compact
                      onPressPreview={isSubmissionLocked ? undefined : onPressPreview}
                      onPressVideo={isSubmissionLocked ? undefined : onPressVideo}
                    />
                  ))}
                  {stripAttachments.length > compactAttachmentLimit ? (
                    <View className="size-[30px] items-center justify-center rounded-lg bg-subtle-strong">
                      <Text className="text-foreground-muted text-2xs font-goat-bold">
                        +{stripAttachments.length - compactAttachmentLimit}
                      </Text>
                    </View>
                  ) : null}
                </View>
              ) : null}
              <View
                className="min-w-0 shrink flex-row items-center"
                style={compactEditor.isWide ? { flex: 1, justifyContent: "flex-end" } : undefined}
              >
                {modelControl}
                {layoutTokens.hideVoice ? null : (
                  <ComposerDictationStartAction
                    size={hasSidebarTabBar ? "large" : "regular"}
                    state={voiceInput.state}
                    isAvailable={voiceInput.isAvailable}
                    disabled={isSubmissionLocked || voiceInput.liveActive}
                    onStart={voiceInput.start}
                    onCancel={voiceInput.cancel}
                  />
                )}
                {showStopAction ? (
                  <ComposerActionButton
                    size={hasSidebarTabBar ? "large" : "regular"}
                    accessibilityLabel={stop.stopLabel}
                    icon="stop.fill"
                    variant="danger"
                    disabled={stop.stopDisabled}
                    onPress={stop.stop}
                  />
                ) : showResumeAction ? (
                  <ComposerActionButton
                    size={hasSidebarTabBar ? "large" : "regular"}
                    accessibilityLabel={gt("Resume thread")}
                    icon="play"
                    disabled={!props.canOperateThread || resumingQueue || stop.replacementBlocked}
                    onPress={() => void handleResumeQueue()}
                  />
                ) : (
                  <LivePrimaryAction
                    target={!hasContent && !props.isDraft && !layoutTokens.hideVoice && !queuedEdit ? liveTarget : null}
                    size={hasSidebarTabBar ? "large" : "regular"}
                    disabled={isSubmissionLocked || voiceInput.micBusy || !props.canOperateThread ||
                      props.connectionState !== "connected" || isRemoteMachineThread(props.selectedThread) ||
                      modelUnavailable || sendBlockedReason !== null}
                  >
                  <SendActionButton
                    size={hasSidebarTabBar ? "large" : "regular"}
                    accessibilityLabel={sendBlockedReason ?? sendLabel}
                    presentation={sendPresentation}
                    disabled={!canSend}
                    onSend={handleSend}
                  />
                  </LivePrimaryAction>
                )}
              </View>
            </ComposerDictationDraftContent>
          </View>
          <Animated.View
            accessibilityElementsHidden={!isToolbarVisible}
            collapsable={false}
            importantForAccessibility={isToolbarVisible ? "auto" : "no-hide-descendants"}
            pointerEvents={isToolbarVisible ? "auto" : "none"}
            style={{ position: "absolute", bottom: hasSidebarTabBar ? 9 : 2, left: 0, right: 0 }}
          >
            <ComposerDictationToolbar
              showsDictation={isVoiceInputPresented}
              visible={isToolbarVisible}
            >
              <ComposerToolbarRow
                paddingBottom={0}
                paddingHorizontal={0}
                paddingTop={0}
                style={{ gap: 0 }}
              >
                <ComposerDictationCancelAction
                  size={hasSidebarTabBar ? "large" : "regular"}
                  presentation={voicePresentation}
                  onCancel={voiceInput.cancel}
                />
                {isVoiceInputPresented ? (
                  <ComposerDictationStatus
                    audioLevels={voiceInput.audioLevels}
                    elapsedSeconds={voiceInput.elapsedSeconds}
                    phase={voiceInput.state.phase}
                    presentation={voicePresentation}
                    onDismissError={voiceInput.cancel}
                  />
                ) : (
                  <View className="min-w-0 flex-1 flex-row items-center justify-between">
                    <ComposerAttachmentButton
                      persistence={props.persistence}
                      size={hasSidebarTabBar ? "large" : "regular"}
                      disabled={isSubmissionLocked}
                      supportsFiles={Boolean(
                        props.serverConfig?.environment.capabilities.fileAttachments,
                      )}
                      onPickMedia={props.onPickDraftMedia}
                      onPickFiles={props.onPickDraftFiles}
                      onTakePhoto={props.onCaptureDraftPhoto}
                      onOpenMediaStudio={
                        !props.isDraft
                          ? () =>
                              openMobileMediaStudio({
                                environmentId: props.environmentId,
                              })
                          : undefined
                      }
                    />
                    {modelControl}
                  </View>
                )}
                <View className="shrink-0 flex-row items-center">
                  <ComposerDictationPrimaryAction
                    size={hasSidebarTabBar ? "large" : "regular"}
                    state={voiceInput.state}
                    presentation={voicePresentation}
                    isAvailable={voiceInput.isAvailable}
                    disabled={isSubmissionLocked || voiceInput.liveActive}
                    onStart={voiceInput.start}
                    onConfirm={voiceInput.stop}
                    onCancel={voiceInput.cancel}
                  />
                  {showStopAction ? (
                    <ComposerActionButton
                      size={hasSidebarTabBar ? "large" : "regular"}
                      accessibilityLabel={stop.stopLabel}
                      icon="stop.fill"
                      variant="danger"
                      disabled={stop.stopDisabled}
                      onPress={stop.stop}
                    />
                ) : voiceInput.state.phase === "recording" ? (
                  <ComposerActionButton
                    size={hasSidebarTabBar ? "large" : "regular"}
                    accessibilityLabel={gt("Stop and send")}
                    icon="arrow.up"
                    variant="primary"
                    onPress={voiceInput.stopAndSend}
                  />
                ) : showResumeAction && voicePresentation.showsSend ? (
                    <ComposerActionButton
                      size={hasSidebarTabBar ? "large" : "regular"}
                      accessibilityLabel={gt("Resume thread")}
                      icon="play"
                      disabled={!props.canOperateThread || resumingQueue || stop.replacementBlocked}
                      onPress={() => void handleResumeQueue()}
                    />
                  ) : voicePresentation.showsSend ? (
                    <SendActionButton
                      size={hasSidebarTabBar ? "large" : "regular"}
                      accessibilityLabel={sendBlockedReason ?? sendLabel}
                      presentation={sendPresentation}
                      disabled={!canSend}
                      onSend={handleSend}
                    />
                  ) : null}
                </View>
              </ComposerToolbarRow>
            </ComposerDictationToolbar>
          </Animated.View>
        </ComposerSurface>

        <ThreadOperateNotice
          environmentId={uploadEnvironmentId}
          connected={props.connectionState === "connected"}
        />
      </Animated.View>

      <VideoPreviewModal source={previewVideo} onRequestClose={closePreview} />
      <FilePreviewModal source={previewFile} onRequestClose={closePreview} />
    </Animated.View>
  );
};
