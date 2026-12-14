// The shell seam (surfaces.shell.ts, P14-5) defines what the entry closure uses; this barrel re-exports it by name, so
// lazy and route code importing these from here gets the very same objects.
export {
  appendArtifactRevisionDraft, closeShortcutsHelp, closeThreadRightPanelTab, ComputerUseEmergencyStopCoordinator, confirmDialog,
  connectAppearanceHost, connectKeybindingsHost, connectSnoozeSettings, copyThreadReferenceMarkdown, DesktopRestartCoordinator,
  DeviceSystemCoordinator, GeneralSettingsScreen, getThreadConfirmations, Goat2BrowserHost, hasClosedRightPanelViews,
  hasFavoriteEditorBridge, initializeAppearance, installCleanupPort, installDiskUsagePort, installGoat2InboxPort,
  installProviderPort, installStorageCleanupSettingsWrite, installWorkspaceRestorePort, isConfirmDialogActive,
  isDefaultKeybindingCommand, isGoat2RailCustomized, KeyboardShortcutsDialog, loadDeferredSurfaces, mountAppearanceGuard,
  moveWorkspaceFocus, openArtifactInThreadPanel, openCommandPalette, openExternalUrl, openPaletteProject,
  openPathInFavoriteEditor, openShortcutsHelp, preloadDeferredSurfaces, ProviderUpdatesAction, RailAccountMenu,
  RailDestinationTooltip, RailHostPressureWarning, RailMorePopover, RemoteViewerIndicator, remoteReadToast,
  reopenClosedRightPanelView, requestThreadRename, resolveGoat2RailDestinations, resolveHostThreadSearcher,
  resolveKeybindingCommand, RestartActiveWorkDialog, RestartProgressOverlay, setGoat2InboxSource, setHostProjectClones,
  setV1Location, setV1Navigator, shortcutActionToast, showUpdateAppliedToast, SidebarResizeHandle, startWorkspaceFocus,
  StorageSettingsScreen, ThreadTitlebarControls, toggleShortcutsHelp, toggleThreadBrowser, toggleThreadDiffPanel,
  toggleThreadRightPanel, toggleThreadRightPanelMaximized, unmodifiedKeybindingCommands, UpdateRecoveryBanner,
  useForgeCapability, usePublishHostProjects, useRailJumpShortcutLabels, useShortcutsHelpOpen,
  useSidebarActivityShortcutLabel, useSidebarActivityToggle, useThreadRightPanel, useThreadSidebarWidth, useV1InboxSummary,
  V1Alert, V1AlertDescription, V1AppRootOverlay, V1BotFace, V1BotFaceAt, V1Boundary, V1CommandPalette,
  V1DiskPressureNotificationCoordinator, V1DiskUsageSection, V1FleetScreen, V1FleetSidebar, V1I18n, V1InboxDetail,
  V1InboxScreen, V1InboxSidebar, v1Notifications, V1ProjectCloneToastCoordinator, V1ThreadRightPanel, V1TooltipProvider,
  V1WorktreeCleanupNotice, V1WorktreeSettingsSection, V1WorktreeTableSection,
} from "./surfaces.shell.ts";
import { createElement, lazy, Suspense } from "react";
export { DEFAULT_SIDEBAR_ROW_LAYOUT, getSidebarRowLayout, setSidebarRowLayout, useSidebarRowLayout } from "./sidebar/sidebarRowLayout.ts";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts/settings";
// The surfaces barrel: every lifted v1 surface GOAT 2 mounts, typed against surfaces.types.ts (see there), whose
// declared types GOAT 2 code imports from here (the export type * below; this file's own exports win over it).
import type * as Api from "./surfaces.types.ts";
export type * from "./surfaces.types.ts";
export { addComposerFolders, notifyFileAttachmentsUnavailable } from "./composer/folderDrop.ts";
import { ProviderInstanceId } from "@goat2/contracts";
import { resolveProviderSkillsForCwd, resolveProviderSlashCommandsForCwd } from "./lib/providerSkills.ts";
import { useProviderWorkspaceSnapshotRefresh } from "./components/chat/useProviderWorkspaceSnapshotRefresh.ts";
import { GOAT2_ENVIRONMENT_ID } from "./environment.ts";
import { tryToServerProvider } from "./providerPort.ts";
export { useComposerAttachmentUploads } from "./useComposerAttachmentUploads.ts";
import { toastManager } from "./components/ui/toast";
import { projectGroupTitleNeedsUpdate } from "./components/settings/ProjectSettingsPanel.logic";
export const projectTitleNeedsUpdate: typeof Api.projectTitleNeedsUpdate = (title, custom, next, edited) => projectGroupTitleNeedsUpdate([{ title, hasCustomTitle: custom }], next, edited);
export const projectSettingsToast: typeof Api.projectSettingsToast = (type, title, description) => { toastManager.add({ type, title, ...(description ? { description } : {}) }); };
export { forkOperation } from "./forkOperation.ts";
import {
  DEFAULT_GENERAL_CLIENT_SETTINGS as GENERAL_CLIENT_DEFAULTS,
  isValidBrowserSearchUrlTemplate as isValidBrowserSearchUrlTemplateFn,
  scrollToSettingsTarget as scrollToSettingsTargetFn,
  updateGeneralClientSettings as updateGeneralClientSettingsFn,
  useGeneralClientSettings as useGeneralClientSettingsFn,
  useV1DiffHideTestFiles as useV1DiffHideTestFilesFn,
  V1SettingResetButton as SettingsResetButtonComp,
  V1SettingsButton as SettingsButtonComp,
  V1SettingsInput as SettingsInputComp,
  V1SettingsRow as SettingsRowComp,
  V1SettingsSection as SettingsSectionComp,
  V1SettingsSelect as SettingsSelectComp,
  V1SettingsSwitch as SettingsSwitchComp,
} from "./generalSettingsBridge.tsx";
import { V1ThreadTimeline as ThreadTimeline } from "./timeline/V1ThreadTimeline.tsx";
export {
  closeThreadFindForSurface,
  openThreadFindForId,
  openThreadFindQueryForId,
  useThreadFindQueryForId,
} from "./timeline/openThreadFind.ts";
import { V1ThreadTerminal as ThreadTerminal, useThreadTerminalDrawer as useTerminalDrawer } from "./V1ThreadTerminal.tsx";
import { replaceArtifactInThreadPanel as replaceArtifactInPanel, useThreadPanelArtifact as usePanelArtifact } from "./rightPanel/artifactPanel.ts";
import { useV1RequestDock as useRequestDock } from "./dock/useRequestDock.tsx";
import { V1ThreadComposer as ThreadComposer } from "./composer/V1ThreadComposer.tsx";
import { ComposerPromptEditor } from "./composer/ComposerPromptEditor.tsx";
import { createThreadChipAttrs } from "./composer/composerChipNodes.tsx";
import {
  collapseCapabilityContextForDraft,
  expandCapabilityChipsForSend,
} from "./composer/composerCapabilityContext.ts";
import {
  ComposerStashBadge as StashBadge,
  ComposerStashMenu as StashMenu,
} from "./composer/ComposerStashControls.tsx";
import { useThreadComposerState } from "./composer/useThreadComposerState.ts";
import { useComposerTriggers } from "./composer/useComposerTriggers.ts";
import { joinReviewComments, messageWithReviewComments, removeReviewComments, ReviewCommentChips, reviewCommentsSummary, splitReviewComments, useThreadReviewComments } from "./changes/threadReviewComments.tsx";
import type { ReviewCommentContext } from "./reviewCommentContext";
import { joinPreviewAnnotations, messageWithPreviewAnnotations, PreviewAnnotationChips, previewAnnotationsSummary, removeThreadPreviewAnnotations, splitPreviewAnnotations, useThreadPreviewAnnotations } from "./browser/threadPreviewAnnotations.tsx";
import type { PreviewAnnotationPayload } from "@goat2/contracts";
import { V1BotMarkdown as BotMarkdown } from "./BotMarkdown.tsx";
import { QRCodeSvg } from "./components/ui/qr-code";
import { V1ProviderSubagentRow as ProviderSubagentRow } from "./agents/V1ProviderSubagentRow.tsx";
import { V1AgentProviderIcon as AgentProviderIcon } from "./agents/V1AgentInlineRow.tsx";
import { V1AgentTimeLabel as AgentTimeLabel } from "./agents/V1AgentTimeLabel.tsx";
import { useClientSettings } from "./hooks/useSettings.ts";


export const useFollowUpBehavior: typeof Api.useFollowUpBehavior = () =>
  useClientSettings((s) => s.followUpBehavior);
export const V1ProviderSubagentRow: typeof Api.V1ProviderSubagentRow = ProviderSubagentRow;
export const V1AgentProviderIcon: typeof Api.V1AgentProviderIcon = AgentProviderIcon;
export const V1AgentTimeLabel: typeof Api.V1AgentTimeLabel = AgentTimeLabel;
// P4-C: the ?v1fixture test page is its own chunk, so the production entry never carries it (entryIsolation.ts).
export const loadV1Fixture: typeof Api.loadV1Fixture = () => import("./fixture/V1Fixture.tsx").then((m) => m.V1Fixture);
export { Popover, PopoverPopup, PopoverTrigger } from "./components/ui/popover.tsx";
export { launchMuxTerminal, MUX_THREAD_DROP_EVENT, muxThreadDropTargetProps, MuxTerminalPane, openTerminalInDrawer, useActiveTerminalThreadIds, useDrawerTerminalThreadIds, useMuxTerminalFolder, useMuxTerminalRows, useThreadDragPoint } from "./mux/muxSeam.tsx";
export { clearTerminalNeedsYou, closeMuxTerminal, confirmMuxTerminalClose, focusedTerminalSurface, focusMuxTerminal, launchMuxTerminalDetailed, onTerminalNeedsYou, refreshTerminalWatch, setAdjacentTerminalResolver, setTerminalManualTitle, setTerminalMuted, setTerminalToggleOverride, terminalLastFocusedAt, terminalOutputTail, terminalRuntimeOf, terminalSurface, useTerminalRuntime, useTerminalRuntimeRevision, useTerminalSurfacesVersion } from "./mux/muxSeam.tsx";
export {
  firstHealthyProviderSelection,
  resetNewThreadWorkspace,
  setRemoteNewThreadOptions,
  targetNewThreadMachine,
  useLastUsedModelSelection,
  writePersistedLastUsedModel,
} from "./newThreadDraft.ts";
export { projectCloneProgressSummary } from "@goat2/contracts";
export const V1ThreadComposer: typeof Api.V1ThreadComposer = ThreadComposer;
export const createV1ThreadChipInsertion: typeof Api.createV1ThreadChipInsertion = (threadId, title, machineOrHost) => ({
  type: "composer-thread",
  attrs: createThreadChipAttrs(threadId, title, machineOrHost),
});
export const expandV1CapabilityChipsForSend: typeof Api.expandV1CapabilityChipsForSend =
  expandCapabilityChipsForSend;
export const collapseV1CapabilityContextForDraft: typeof Api.collapseV1CapabilityContextForDraft =
  collapseCapabilityContextForDraft;
export const V1ComposerEditor: typeof Api.V1ComposerEditor = ComposerPromptEditor;
const LazyComposerTriggerMenu = lazy(() =>
  import("./composer/ComposerTriggerMenu.tsx").then((m) => ({ default: m.ComposerTriggerMenu })),
);
export const V1ComposerTriggerMenu: typeof Api.V1ComposerTriggerMenu = function V1ComposerTriggerMenu(props) {
  if (!props.open) return null;
  return createElement(Suspense, { fallback: null }, createElement(LazyComposerTriggerMenu, props));
};
export const V1ComposerStashBadge: typeof Api.V1ComposerStashBadge = StashBadge;
export const V1ComposerStashMenu: typeof Api.V1ComposerStashMenu = StashMenu;
export const useV1ThreadComposerState: typeof Api.useV1ThreadComposerState = useThreadComposerState;
export const useV1ComposerTriggers: typeof Api.useV1ComposerTriggers = useComposerTriggers;
export const useV1ProviderCommands: typeof Api.useV1ProviderCommands = (entry, cwd) => {
  const { refresh } = useProviderWorkspaceSnapshotRefresh({ environmentId: GOAT2_ENVIRONMENT_ID,
    gitCwd: cwd, instanceId: entry ? ProviderInstanceId.make(entry.instanceId) : undefined });
  const decoded = entry ? tryToServerProvider(entry) : null;
  return { commands: decoded ? resolveProviderSlashCommandsForCwd(decoded, cwd) : [], skills: decoded ? resolveProviderSkillsForCwd(decoded, cwd) : [], refresh };
};
export type { InboxFilter as V1InboxFilter } from "./inbox/InboxScreen.tsx";
export const V1BotMarkdown: typeof Api.V1BotMarkdown = BotMarkdown;
// The comments GOAT 2 code hands back are the ones useThreadComments gave it.
export const reviewComments: typeof Api.reviewComments = {
  useThreadComments: useThreadReviewComments,
  messageWith: (text, comments) => messageWithReviewComments(text, comments as ReadonlyArray<ReviewCommentContext>),
  remove: removeReviewComments,
  Chips: ReviewCommentChips as unknown as typeof Api.reviewComments.Chips,
  split: splitReviewComments,
  join: joinReviewComments,
  summary: reviewCommentsSummary,
};
export const previewAnnotations: typeof Api.previewAnnotations = {
  useThreadAnnotations: useThreadPreviewAnnotations,
  messageWith: (text, annotations) => messageWithPreviewAnnotations(text, annotations as ReadonlyArray<PreviewAnnotationPayload>),
  remove: removeThreadPreviewAnnotations,
  Chips: PreviewAnnotationChips as unknown as typeof Api.previewAnnotations.Chips,
  split: splitPreviewAnnotations,
  join: joinPreviewAnnotations,
  summary: previewAnnotationsSummary,
};
export const NotificationSettingsScreen: typeof Api.NotificationSettingsScreen = lazy(() => import("./NotificationSettingsScreen.tsx").then((m) => ({ default: m.NotificationSettingsScreen })));
export const AboutSettingsScreen: typeof Api.AboutSettingsScreen = lazy(() => import("./AboutSettingsScreen.tsx").then((m) => ({ default: m.AboutSettingsScreen })));
export const V1UsageScreen: typeof Api.V1UsageScreen = lazy(() => import("./usage/V1UsageScreen.tsx").then((m) => ({ default: m.V1UsageScreen })));
export const V1PullRequestsScreen: typeof Api.V1PullRequestsScreen = lazy(() => import("./forge/V1PullRequestsScreen.tsx").then((m) => ({ default: m.V1PullRequestsScreen })));
export const V1QRCodeSvg: typeof Api.V1QRCodeSvg = QRCodeSvg;

export const AppearanceSettingsScreen: typeof Api.AppearanceSettingsScreen = lazy(() => import("./AppearanceSettingsScreen").then((m) => ({ default: m.AppearanceSettingsScreen })));
export const DeveloperSettingsScreen: typeof Api.DeveloperSettingsScreen = lazy(() => import("./DeveloperSettingsScreen").then((m) => ({ default: m.DeveloperSettingsScreen })));
export const ShortcutsSettingsScreen: typeof Api.ShortcutsSettingsScreen = lazy(() => import("./ShortcutsSettingsScreen").then((m) => ({ default: m.ShortcutsSettingsScreen })));
export const DEFAULT_GENERAL_CLIENT_SETTINGS: typeof Api.DEFAULT_GENERAL_CLIENT_SETTINGS = { ...GENERAL_CLIENT_DEFAULTS, projectsSidebarEnabled: DEFAULT_CLIENT_SETTINGS.projectsSidebarEnabled };
export const useGeneralClientSettings: typeof Api.useGeneralClientSettings = () => {
  const settings = useGeneralClientSettingsFn();
  const projectsSidebarEnabled = useClientSettings((value) => value.projectsSidebarEnabled);
  return { ...settings, projectsSidebarEnabled };
};
export const updateGeneralClientSettings: typeof Api.updateGeneralClientSettings = updateGeneralClientSettingsFn;
export const useV1DiffHideTestFiles: typeof Api.useV1DiffHideTestFiles = useV1DiffHideTestFilesFn;
export const isValidBrowserSearchUrlTemplate: typeof Api.isValidBrowserSearchUrlTemplate = isValidBrowserSearchUrlTemplateFn;
export const scrollToSettingsTarget: typeof Api.scrollToSettingsTarget = scrollToSettingsTargetFn;
export const V1SettingsSection: typeof Api.V1SettingsSection = SettingsSectionComp;
export const V1SettingsRow: typeof Api.V1SettingsRow = SettingsRowComp;
export const V1SettingResetButton: typeof Api.V1SettingResetButton = SettingsResetButtonComp;
export const V1SettingsSwitch: typeof Api.V1SettingsSwitch = SettingsSwitchComp;
export const V1SettingsSelect: typeof Api.V1SettingsSelect = SettingsSelectComp;
export const V1SettingsInput: typeof Api.V1SettingsInput = SettingsInputComp;
export const V1SettingsButton: typeof Api.V1SettingsButton = SettingsButtonComp;
export const SkillsMcpSettingsScreen: typeof Api.SkillsMcpSettingsScreen = lazy(() => import("./SkillsMcpSettingsScreen").then((m) => ({ default: m.SkillsMcpSettingsScreen })));
export const DeviceSettingsScreen: typeof Api.DeviceSettingsScreen = lazy(() => import("./device/DeviceSettingsScreen").then((m) => ({ default: m.DeviceSettingsScreen })));
export const V1ThreadTimeline: typeof Api.V1ThreadTimeline = ThreadTimeline;
export const V1ThreadTerminal: typeof Api.V1ThreadTerminal = ThreadTerminal;
export const useThreadTerminalDrawer: typeof Api.useThreadTerminalDrawer = useTerminalDrawer;
export const replaceArtifactInThreadPanel: typeof Api.replaceArtifactInThreadPanel = replaceArtifactInPanel;
export const useThreadPanelArtifact: typeof Api.useThreadPanelArtifact = usePanelArtifact;
export const useV1RequestDock: typeof Api.useV1RequestDock = useRequestDock as typeof Api.useV1RequestDock;


// v1 WorktreeCleanupNotice and WorktreeCleanupPreviewPanel @ 916b5ccc1b2.
export { WorkspaceRestoreBanner } from "./WorkspaceRestoreBanner";
export { Goat2WorktreeCleanupPreviewPanel as V1WorktreeCleanupPreviewPanel } from "./worktreeCleanup.tsx";


// P3-G / S12: Forge GitActionsControl, Thread PR chip, and Pull Requests panel tabs.
export { installForgePort } from "./forge/forgePort.ts";
// Lane goat2_pr_presentation_parity S3: GOAT 1's work-row pull request chips on the bot home task rows.
export { BotTaskPullRequestChips as V1BotTaskPullRequestChips, botTaskPullRequestsSpokenLabel } from "./botHome/BotTaskPullRequestChips.tsx";
export { generalElapsed, generalStepName, generalWorkCopy, projectGeneralWork, type GeneralState, presentWorkerCommand, presentWorkerMcpToolCall } from "./botHome/workerStepTools.ts";

// Computer Use thread status strip, status pill, Esc emergency stop notice/hook, and history receipt rows.
import {
  ThreadComputerUseStrip as ThreadComputerUseStripComp,
  hasActiveComputerUseStrip as hasActiveComputerUseStripFn,
} from "./cua/index.ts";
export const ThreadComputerUseStrip: typeof Api.ThreadComputerUseStrip = ThreadComputerUseStripComp;
export const hasActiveComputerUseStrip: typeof Api.hasActiveComputerUseStrip = hasActiveComputerUseStripFn;

import {
  notifyDeleteReceiptsChanged as notifyDeleteReceiptsChangedFn,
  showThreadDeletedUndoToast as showThreadDeletedUndoToastFn,
  subscribeDeleteReceiptsChanged as subscribeDeleteReceiptsChangedFn,
} from "./sidebar/threadDeleteUndoToast.ts";
const LazySoftDeletedThreadsShelf = lazy(() =>
  import("./sidebar/SoftDeletedThreadsShelf.tsx").then((m) => ({ default: m.SoftDeletedThreadsShelf })),
);
export const V1SoftDeletedThreadsShelf: typeof Api.V1SoftDeletedThreadsShelf = function V1SoftDeletedThreadsShelf(props) {
  return createElement(Suspense, { fallback: null }, createElement(LazySoftDeletedThreadsShelf, props));
};
export const showThreadDeletedUndoToast: typeof Api.showThreadDeletedUndoToast = showThreadDeletedUndoToastFn;
export const notifyDeleteReceiptsChanged: typeof Api.notifyDeleteReceiptsChanged = notifyDeleteReceiptsChangedFn;
export const subscribeDeleteReceiptsChanged: typeof Api.subscribeDeleteReceiptsChanged = subscribeDeleteReceiptsChangedFn;

import { ComposerQueuedMessages as ComposerQueuedMessagesComp } from "./composer/ComposerQueuedMessages.tsx";
import { ThreadComposerBannerStack as ThreadComposerBannerStackComp } from "./composer/ThreadComposerBannerStack.tsx";
import { deriveStopAgentsTargetsForChildren as deriveStopAgentsTargetsForChildrenFn, pendingBackgroundWorkHoldsTurn as pendingBackgroundWorkHoldsTurnFn, stopParentBackgroundWork as stopParentBackgroundWorkFn } from "./composer/threadComposerBanners.ts";
import { cardActiveRun as cardActiveRunFn } from "./timeline/timelineHelpers.tsx";
// Eager on purpose (about 5 KB gzip): the queue banner must show in the same render as the queue it lists. Behind
// lazy() + Suspense it appeared a chunk load later, so a queued steer or a queue already waiting when a thread opens
// left no banner and no Steer button (owner 2026-12-04 steer flash, steerFlash.test.tsx, imeGuards.test.tsx).
export const V1QueuedMessagesBanner: typeof Api.V1QueuedMessagesBanner = ComposerQueuedMessagesComp;
export const V1ThreadComposerBannerStack: typeof Api.V1ThreadComposerBannerStack = ThreadComposerBannerStackComp;
export const deriveStopAgentsTargetsForChildren: typeof Api.deriveStopAgentsTargetsForChildren = deriveStopAgentsTargetsForChildrenFn;
export const pendingBackgroundWorkHoldsTurn: typeof Api.pendingBackgroundWorkHoldsTurn = pendingBackgroundWorkHoldsTurnFn;
export const stopParentBackgroundWork: typeof Api.stopParentBackgroundWork = stopParentBackgroundWorkFn;
export const cardActiveRun: typeof Api.cardActiveRun = cardActiveRunFn;

export { workspaceAreaProps } from "./lib/workspaceFocus";

// PART_HOT W4 §6 W3-W6: what single GOAT 2 callers and their tests took from seam files by path.
import { machineSample as machineSampleFn, useFleetLoad as useFleetLoadFn } from "./hostLoad.ts";
import { pushSidebarUndo as pushSidebarUndoFn } from "./components/sidebar/sidebarUndoStore.ts";
import { CHAT_LANE_PADDING as CHAT_LANE_PADDING_VALUE } from "./timeline/chatLanePadding.ts";
import { parseStandaloneComposerSlashCommand as parseStandaloneComposerSlashCommandFn } from "./composer-logic.ts";
import { formatCloneFailureMessage as formatCloneFailureMessageFn } from "./projectCloneFormatting.ts";
import {
  getAgentCursorSettings as getAgentCursorSettingsFn,
  getHostAgentCursorSettings as getHostAgentCursorSettingsFn,
  resetAgentCursorSettingsForTests as resetAgentCursorSettingsForTestsFn,
  syncHostAgentCursorSettings as syncHostAgentCursorSettingsFn,
} from "./browser/agentCursorSettings.ts";
import { useCuaCopy as useCuaCopyFn } from "./cua/cuaCopy.ts";
import { useEscEmergencyStop as useEscEmergencyStopFn } from "./cua/ComputerUseEscStopNotice.tsx";
import { deriveThreadComputerUseStatus as deriveThreadComputerUseStatusFn } from "./cua/ThreadComputerUseStrip.tsx";
import {
  noteBrowserOwner as noteBrowserOwnerFn,
  notePersonInput as notePersonInputFn,
  reloadPersonHoldsForTests as reloadPersonHoldsForTestsFn,
  usePersonHeldBrowserTabs as usePersonHeldBrowserTabsStore,
} from "./browser/personHold.ts";
import { countFleetUpdateMachines as countFleetUpdateMachinesFn } from "./updates/updateEverything.logic.ts";
import { useNavigate as useV1NavigateFn } from "./npm-shims/tanstack-react-router";
export const useFleetLoad: typeof Api.useFleetLoad = useFleetLoadFn;
export const machineSample: typeof Api.machineSample = machineSampleFn;
export const pushSidebarUndo: typeof Api.pushSidebarUndo = pushSidebarUndoFn;
export const CHAT_LANE_PADDING: typeof Api.CHAT_LANE_PADDING = CHAT_LANE_PADDING_VALUE;
export const parseStandaloneComposerSlashCommand: typeof Api.parseStandaloneComposerSlashCommand = parseStandaloneComposerSlashCommandFn;
export const formatCloneFailureMessage: typeof Api.formatCloneFailureMessage = formatCloneFailureMessageFn;
export const syncHostAgentCursorSettings: typeof Api.syncHostAgentCursorSettings = syncHostAgentCursorSettingsFn;
export const getHostAgentCursorSettings: typeof Api.getHostAgentCursorSettings = getHostAgentCursorSettingsFn;
export const getAgentCursorSettings: typeof Api.getAgentCursorSettings = getAgentCursorSettingsFn;
export const resetAgentCursorSettingsForTests: typeof Api.resetAgentCursorSettingsForTests = resetAgentCursorSettingsForTestsFn;
export const useCuaCopy: typeof Api.useCuaCopy = useCuaCopyFn;
export const useEscEmergencyStop: typeof Api.useEscEmergencyStop = useEscEmergencyStopFn;
export const deriveThreadComputerUseStatus: typeof Api.deriveThreadComputerUseStatus = deriveThreadComputerUseStatusFn;
export const usePersonHeldBrowserTabs: typeof Api.usePersonHeldBrowserTabs = usePersonHeldBrowserTabsStore;
export const noteBrowserOwner: typeof Api.noteBrowserOwner = noteBrowserOwnerFn;
export const notePersonInput: typeof Api.notePersonInput = notePersonInputFn;
export const reloadPersonHoldsForTests: typeof Api.reloadPersonHoldsForTests = reloadPersonHoldsForTestsFn;
export const countFleetUpdateMachines: typeof Api.countFleetUpdateMachines = countFleetUpdateMachinesFn;
export const useV1Navigate: typeof Api.useV1Navigate = useV1NavigateFn;
