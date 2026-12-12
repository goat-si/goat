export { Alert as V1Alert, AlertDescription as V1AlertDescription } from "./components/ui/alert.tsx";
import { lazy } from "react";
import { mountAppearanceGuard as mountAppearanceGuardFn } from "./appearance/AppearanceGuard.tsx";
import { deferredSurface, preloadWhenIdle } from "./deferredSurface.ts";
import { deferredDialog } from "./deferredDialog.ts";
import type { KeyboardShortcutsDialogProps } from "./KeyboardShortcutsDialog.tsx";
import { closeShortcutsHelp as closeShortcutsHelpFn } from "./shortcutsHelpStore.ts";
import { ExpandedImageDialog as DeferredExpandedImageDialog } from "./deferredExpandedImageDialog.ts";
import { HelpDocsDialog as DeferredHelpDocsDialog, ReportProblemDialog as DeferredReportProblemDialog } from "./help/deferredHelpDialogs.ts";
import { RightPanelLoadFailed } from "./rightPanel/RightPanelLoadFailed.tsx";
import { featureSlotHost } from "./feature-slots/FeatureSlot.tsx";
import { OpenCommandPaletteDialog } from "./components/CommandPalette.tsx";
export { DEFAULT_SIDEBAR_ROW_LAYOUT, getSidebarRowLayout, setSidebarRowLayout, useSidebarRowLayout } from "./sidebar/sidebarRowLayout.ts";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts/settings";
// The surfaces barrel: every lifted v1 surface GOAT 2 mounts, typed against surfaces.types.ts (see there), whose
// declared types GOAT 2 code imports from here (the export type * below; this file's own exports win over it).
import type * as Api from "./surfaces.types.ts";
export type * from "./surfaces.types.ts";
import { composerDraftKeyForThread, setComposerDraftText } from "./composer/composerDraftStore.ts";
export const appendArtifactRevisionDraft: typeof Api.appendArtifactRevisionDraft = (threadId, text) => {
  setComposerDraftText(composerDraftKeyForThread(threadId), (existing) => existing.trim() ? existing + "\n\n" + text : text);
};
export { addComposerFolders, notifyFileAttachmentsUnavailable } from "./composer/folderDrop.ts";
import { ProviderInstanceId } from "@goat2/contracts";
import { resolveProviderSkillsForCwd, resolveProviderSlashCommandsForCwd } from "./runtime-overrides/client-runtime/providerSkills.ts";
import { useProviderWorkspaceSnapshotRefresh } from "./components/chat/useProviderWorkspaceSnapshotRefresh.ts";
import { GOAT2_ENVIRONMENT_ID } from "./environment.ts";
import { tryToServerProvider } from "./providerPort.ts";
export { useComposerAttachmentUploads } from "./useComposerAttachmentUploads.ts";
import { toastManager } from "./components/ui/toast";
import { projectGroupTitleNeedsUpdate } from "./components/settings/ProjectSettingsPanel.logic";
import { copyThreadReference } from "./lib/copyThreadReference";
import { hasFavoriteEditorBridge as hasFavoriteEditorBridgeFn, openPathInFavoriteEditor as openPathInFavoriteEditorFn } from "./editorPreferences";
import { readLocalApi } from "./localApi";
import { threadLinkMarkdown } from "./sidebar/threadMenu.ts";
export const projectTitleNeedsUpdate: typeof Api.projectTitleNeedsUpdate = (title, custom, next, edited) => projectGroupTitleNeedsUpdate([{ title, hasCustomTitle: custom }], next, edited);
export const projectSettingsToast: typeof Api.projectSettingsToast = (type, title, description) => { toastManager.add({ type, title, ...(description ? { description } : {}) }); };
export const shortcutActionToast: typeof Api.shortcutActionToast = (type, title, description) => { toastManager.add({ type, title, ...(description ? { description } : {}) }); };
export const remoteReadToast: typeof Api.remoteReadToast = (message) => { toastManager.add({ type: "info", title: message }); };
export { forkOperation } from "./forkOperation.ts";
export const copyThreadReferenceMarkdown: typeof Api.copyThreadReferenceMarkdown = (card) => {
  const safeCard = card.title.trim().length > 0 ? card : { ...card, title: "Thread" };
  return copyThreadReference({
    kind: "thread",
    value: threadLinkMarkdown(safeCard),
    clipboardTarget: "thread",
    successTitle: "Thread copied",
    failureTitle: "Failed to copy thread",
  });
};
export const hasFavoriteEditorBridge: typeof Api.hasFavoriteEditorBridge = hasFavoriteEditorBridgeFn;
export const openPathInFavoriteEditor: typeof Api.openPathInFavoriteEditor = (cwd, projectRoot) =>
  openPathInFavoriteEditorFn(cwd, projectRoot ? { projectRoot } : undefined);
export const openExternalUrl: typeof Api.openExternalUrl = async (url) => {
  const safeUrl = safeHttpUrl(url);
  if (!safeUrl) throw new Error("Unable to open link.");
  const localApi = readLocalApi();
  if (localApi) {
    await localApi.shell.openExternal(safeUrl);
    return;
  }
  if (typeof window !== "undefined") {
    window.open(safeUrl, "_blank", "noopener,noreferrer");
  }
};
import { safeHttpUrl } from "./safeHttpUrl.ts";
import { V1Boundary as Boundary } from "./V1Boundary.tsx";
import { setGoat2Location, setGoat2Navigator } from "./npm-shims/tanstack-react-router";
import { installProviderPort as installPort, type ProviderPort } from "./providerPort";
import {
  isDefaultKeybindingCommand as isDefaultKeybindingCommandFn,
  resolveCommandForKeyboardEvent as resolveKeybindingCommandFn,
  unmodifiedKeybindingCommands as unmodifiedKeybindingCommandsFn,
} from "./keybindingsStore";
import { connectKeybindingsHost as connectKeybindingsHostFn } from "./keybindingsHostSync";
import {
  connectAppearanceHost as connectAppearanceHostFn,
  initializeAppearance as initializeAppearanceFn,
} from "./hooks/useAppearancePrefs";
import { V1I18n as I18n } from "./i18n.tsx";
import { TooltipProvider as RawTooltipProvider } from "./components/ui/tooltip.tsx";
import { openCommandPalette as openCommandPaletteBus } from "./commandPaletteBus";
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
import { openArtifactInThreadPanel as openArtifactInPanel, replaceArtifactInThreadPanel as replaceArtifactInPanel, useThreadPanelArtifact as usePanelArtifact } from "./rightPanel/artifactPanel.ts";
import { closeThreadRightPanelTab as closeRightPanelTab, toggleThreadBrowser as toggleBrowser, toggleThreadDiffPanel as toggleDiffPanel, toggleThreadRightPanel as toggleRightPanel, useThreadRightPanel as useRightPanel } from "./rightPanel/rightPanelControls.ts";
import { hasClosedRightPanelViews as hasClosedViews, reopenClosedRightPanelView as reopenClosedView } from "./rightPanel/reopenClosedTab.ts";
import { V1AgentsDetailsSection as AgentsDetailsSection } from "./agents/V1AgentsDetailsSection.tsx";
import { useV1RequestDock as useRequestDock } from "./dock/useRequestDock.tsx";
import { prepareThreadShells as prepareShells } from "./sidebar/cardShell.ts";
import { RailAccountMenu as AccountMenu } from "./RailAccountMenu.tsx";
import { ThreadHeaderBreadcrumb as HeaderBreadcrumb } from "./ThreadHeaderBreadcrumb.tsx";
import { ThreadTitlebarControls as TitlebarControls, useThreadSidebarWidth as useSidebarWidth } from "./ThreadSidebarTopBar.tsx";
import {
  useSidebarActivityShortcutLabel as useSidebarActivityShortcutLabelHook,
  useSidebarActivityToggle as useSidebarActivityToggleHook,
  useRailJumpShortcutLabels as useRailJumpShortcutLabelsHook,
} from "./components/sidebar/SidebarViewToggles.tsx";
import { SidebarResizeHandle as ResizeHandle } from "./sidebar/SidebarResizeHandle.tsx";
import { RailMorePopover as MorePopover } from "./sidebar/RailMorePopover.tsx";
import { RailDestinationTooltip as RailTooltip } from "./sidebar/RailDestinationTooltip.tsx";
import {
  isGoat2RailCustomized as isRailCustomized,
  resolveGoat2RailDestinations as resolveRailDests,
} from "./sidebar/railPrefs.ts";
import { ThreadSidebarList as SidebarList } from "./sidebar/ThreadSidebarList.tsx";
import { ThreadSidebarHeader as SidebarHeader } from "./sidebar/ThreadSidebarHeader.tsx";
import { NewThreadHero as Hero, useNewThreadTarget as useNewTarget, usePublishHostProjects as usePublishProjects } from "./NewThreadHero.tsx";
import { V1ThreadComposer as ThreadComposer } from "./composer/V1ThreadComposer.tsx";
import { ComposerPromptEditor } from "./composer/ComposerPromptEditor.tsx";
import { createThreadChipAttrs } from "./composer/composerChipNodes.tsx";
import {
  collapseCapabilityContextForDraft,
  expandCapabilityChipsForSend,
} from "./composer/composerCapabilityContext.ts";
import { ComposerTriggerMenu } from "./composer/ComposerTriggerMenu.tsx";
import {
  ComposerStashBadge as StashBadge,
  ComposerStashMenu as StashMenu,
} from "./composer/ComposerStashControls.tsx";
import { useThreadComposerState } from "./composer/useThreadComposerState.ts";
import { useComposerTriggers } from "./composer/useComposerTriggers.ts";
import { V1BotFaceForCards as BotFaceForCards, BotFaceDrawing } from "./face/BotFaceV1.tsx";
import { useInboxSummary } from "./inbox/inboxSummary.ts";
import { setGoat2InboxSource as setInboxSource, installGoat2InboxPort as installInboxPort } from "./inbox/source.ts";
import { V1SideChatCloseConfirm as SideChatCloseConfirm, V1SideChatSurface as SideChatSurface, V1SideChatToggle as SideChatToggle } from "./sideChat/V1SideChatSurface.tsx";
import * as SideChat from "./sideChat/sideChatPort.ts";
import { joinReviewComments, messageWithReviewComments, removeReviewComments, ReviewCommentChips, reviewCommentsSummary, splitReviewComments, useThreadReviewComments } from "./changes/threadReviewComments.tsx";
import type { ReviewCommentContext } from "./reviewCommentContext";
import { joinPreviewAnnotations, messageWithPreviewAnnotations, PreviewAnnotationChips, previewAnnotationsSummary, removeThreadPreviewAnnotations, splitPreviewAnnotations, useThreadPreviewAnnotations } from "./browser/threadPreviewAnnotations.tsx";
import type { PreviewAnnotationPayload } from "@goat2/contracts";
import { V1BotMarkdown as BotMarkdown } from "./BotMarkdown.tsx";
import { QRCodeSvg } from "./components/ui/qr-code";
import { v1Notifications as notificationKit } from "./notifications.ts";
import { V1ProviderSubagentRow as ProviderSubagentRow } from "./agents/V1ProviderSubagentRow.tsx";
import { V1AgentProviderIcon as AgentProviderIcon } from "./agents/V1AgentInlineRow.tsx";
import { V1AgentTimeLabel as AgentTimeLabel } from "./agents/V1AgentTimeLabel.tsx";
import { V1StartedThreadCanvas as StartedThreadCanvas, V1StartedThreadDetailsProvider as StartedThreadDetailsProvider, V1ThreadDetailsPopover as ThreadDetailsPopover } from "./details/V1ThreadDetailsPopover.tsx";
import { V1AppRootOverlay as AppRootOverlay } from "./V1AppRootOverlay.tsx";
import { confirmWithDialogFallback as confirmDialogFn, isConfirmDialogActive as isConfirmActiveFn } from "./confirmDialog.ts";
import { getClientSettings, useClientSettings } from "./hooks/useSettings.ts";

// P4-C entry split: surfaces the first frame does not need load as their own chunks (deferredSurface.ts), each inside
// its own Suspense; preloadDeferredSurfaces fetches them once the page is idle after the first frame.
// The right panel mounts in every thread view: a chunk that failed to load shows in the panel, never in the thread.
const ThreadRightPanel = deferredSurface(() => import("./rightPanel/V1ThreadRightPanel.tsx").then((m) => m.V1ThreadRightPanel), { failed: RightPanelLoadFailed });
const FleetScreen = deferredSurface(() => import("./fleet/FleetScreen.tsx").then((m) => m.FleetScreen));
const FleetSidebar = deferredSurface(() => import("./fleet/FleetScreen.tsx").then((m) => m.FleetSidebar));
const InboxScreen = deferredSurface(() => import("./inbox/InboxScreen.tsx").then((m) => m.InboxScreen));
const InboxSidebar = deferredSurface(() => import("./inbox/InboxScreen.tsx").then((m) => m.InboxSidebar));
const InboxDetail = deferredSurface(() => import("./inbox/InboxScreen.tsx").then((m) => m.InboxDetail));
const GeneralScreen = deferredSurface(() => import("./GeneralSettingsScreen").then((m) => m.GeneralSettingsScreen));
const StorageScreen = deferredSurface(() => import("./StorageSettingsScreen").then((m) => m.StorageSettingsScreen));
const DiskUsageSection = deferredSurface(() => import("./DiskUsageSection").then((m) => m.V1DiskUsageSection));
const WorktreeTableSection = deferredSurface(() => import("./WorktreeTableSection").then((m) => m.V1WorktreeTableSection));
const WorktreeSettingsSection = deferredSurface(() => import("./WorktreeSettingsSection").then((m) => m.V1WorktreeSettingsSection));
// P14-4a: the keyboard shortcuts dialog is mounted closed in every workspace, so its own chunk (deferredDialog.ts); closing
// goes through its owner or its store, as the dialog's own close does.
const ShortcutsDialog = deferredDialog<KeyboardShortcutsDialogProps>(
  () => import("./KeyboardShortcutsDialog.tsx").then((m) => m.KeyboardShortcutsDialog),
  (props) => props.open,
  (props) => (props.onOpenChange ? props.onOpenChange(false) : closeShortcutsHelpFn()),
);
// Perf-R6: the open command palette's body (components/CommandPalette.tsx) joins the idle preload so Cmd+K finds it loaded.
// P14-4a: so do the dialogs every workspace mounts closed, so a first open finds them loaded.
const DEFERRED_SURFACES = [ThreadRightPanel, FleetScreen, FleetSidebar, InboxScreen, InboxSidebar, InboxDetail, GeneralScreen, StorageScreen, DiskUsageSection, WorktreeTableSection, WorktreeSettingsSection, OpenCommandPaletteDialog, ShortcutsDialog, DeferredHelpDocsDialog, DeferredReportProblemDialog, DeferredExpandedImageDialog, featureSlotHost];
export const preloadDeferredSurfaces: typeof Api.preloadDeferredSurfaces = () => preloadWhenIdle(DEFERRED_SURFACES);
/** Resolves once every deferred surface can render without suspending (tests that render them synchronously). */
export const loadDeferredSurfaces: typeof Api.loadDeferredSurfaces = async () => { await Promise.all(DEFERRED_SURFACES.map((surface) => surface.preload())); };

export const V1Boundary: typeof Api.V1Boundary = Boundary;
export const V1AppRootOverlay: typeof Api.V1AppRootOverlay = AppRootOverlay;
export const confirmDialog: typeof Api.confirmDialog = confirmDialogFn;
export const isConfirmDialogActive: typeof Api.isConfirmDialogActive = isConfirmActiveFn;
export const useFollowUpBehavior: typeof Api.useFollowUpBehavior = () =>
  useClientSettings((s) => s.followUpBehavior);
export const getThreadConfirmations: typeof Api.getThreadConfirmations = () => {
  const settings = getClientSettings();
  return {
    confirmThreadUnpin: settings.confirmThreadUnpin,
    confirmThreadArchive: settings.confirmThreadArchive,
    confirmThreadDelete: settings.confirmThreadDelete,
  };
};
export const V1ProviderSubagentRow: typeof Api.V1ProviderSubagentRow = ProviderSubagentRow;
export const V1AgentProviderIcon: typeof Api.V1AgentProviderIcon = AgentProviderIcon;
export const V1AgentTimeLabel: typeof Api.V1AgentTimeLabel = AgentTimeLabel;
// P4-C: the ?v1fixture test page is its own chunk, so the production entry never carries it (entryIsolation.ts).
export const loadV1Fixture: typeof Api.loadV1Fixture = () => import("./fixture/V1Fixture.tsx").then((m) => m.V1Fixture);
export const prepareThreadShells: typeof Api.prepareThreadShells = prepareShells;
export const RailAccountMenu: typeof Api.RailAccountMenu = AccountMenu;
export const ThreadHeaderBreadcrumb: typeof Api.ThreadHeaderBreadcrumb = HeaderBreadcrumb;
export const ThreadTitlebarControls: typeof Api.ThreadTitlebarControls = TitlebarControls;
export const useSidebarActivityToggle: typeof Api.useSidebarActivityToggle = useSidebarActivityToggleHook;
export const useSidebarActivityShortcutLabel: typeof Api.useSidebarActivityShortcutLabel = useSidebarActivityShortcutLabelHook;
export const useRailJumpShortcutLabels: typeof Api.useRailJumpShortcutLabels = useRailJumpShortcutLabelsHook;
export const useThreadSidebarWidth: typeof Api.useThreadSidebarWidth = useSidebarWidth;
export const SidebarResizeHandle: typeof Api.SidebarResizeHandle = ResizeHandle;
export const RailMorePopover: typeof Api.RailMorePopover = MorePopover;
export const RailDestinationTooltip: typeof Api.RailDestinationTooltip = RailTooltip;
export const resolveGoat2RailDestinations: typeof Api.resolveGoat2RailDestinations = resolveRailDests;
export const isGoat2RailCustomized: typeof Api.isGoat2RailCustomized = isRailCustomized;
export const ThreadSidebarList: typeof Api.ThreadSidebarList = SidebarList;
export const ThreadSidebarHeader: typeof Api.ThreadSidebarHeader = SidebarHeader;
export { SidebarOrganizeProvider } from "./sidebar/SidebarOrganizePopover.tsx";
export { Popover, PopoverPopup, PopoverTrigger } from "./components/ui/popover.tsx";
export const NewThreadHero: typeof Api.NewThreadHero = Hero;
export { NewThreadToolbar } from "./NewThreadToolbar.tsx";
export { launchMuxTerminal, MUX_THREAD_DROP_EVENT, muxThreadDropTargetProps, MuxTerminalPane, openTerminalInDrawer, useActiveTerminalThreadIds, useDrawerTerminalThreadIds, useMuxTerminalFolder, useMuxTerminalRows, useThreadDragPoint } from "./mux/muxSeam.tsx";
export { clearTerminalNeedsYou, closeMuxTerminal, focusedTerminalSurface, focusMuxTerminal, launchMuxTerminalDetailed, onTerminalNeedsYou, refreshTerminalWatch, setAdjacentTerminalResolver, setTerminalManualTitle, setTerminalMuted, setTerminalToggleOverride, terminalLastFocusedAt, terminalOutputTail, terminalRuntimeOf, terminalSurface, useTerminalRuntime, useTerminalRuntimeRevision, useTerminalSurfacesVersion } from "./mux/muxSeam.tsx";
export { NewThreadCanvas } from "./NewThreadCanvas.tsx";
export { NewThreadDetailsToggle } from "./NewThreadDetailsToggle.tsx";
export {
  firstHealthyProviderSelection,
  resetNewThreadWorkspace,
  setRemoteNewThreadOptions,
  targetNewThreadMachine,
  useLastUsedModelSelection,
  writePersistedLastUsedModel,
} from "./newThreadDraft.ts";
export { V1CommandPalette } from "./palette/V1CommandPalette.tsx";
export { ProjectCloneToastCoordinator as V1ProjectCloneToastCoordinator } from "./components/ProjectCloneToastCoordinator";
export { setHostProjectClones } from "./state/projectClones";
export { projectCloneProgressSummary } from "@goat2/contracts";
export { resolveHostThreadSearcher } from "./palette/search.ts";
export const usePublishHostProjects: typeof Api.usePublishHostProjects = usePublishProjects;
export const useNewThreadTarget: typeof Api.useNewThreadTarget = useNewTarget;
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
export const V1ComposerTriggerMenu: typeof Api.V1ComposerTriggerMenu = ComposerTriggerMenu;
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
export const V1BotFace: typeof Api.V1BotFace = BotFaceForCards;
export const V1BotFaceAt: typeof Api.V1BotFaceAt = BotFaceDrawing;
export const V1InboxScreen: typeof Api.V1InboxScreen = InboxScreen as typeof Api.V1InboxScreen;
export const V1InboxSidebar: typeof Api.V1InboxSidebar = InboxSidebar as typeof Api.V1InboxSidebar;
export const V1InboxDetail: typeof Api.V1InboxDetail = InboxDetail as typeof Api.V1InboxDetail;
export type { InboxFilter as V1InboxFilter } from "./inbox/InboxScreen.tsx";
export const V1BotMarkdown: typeof Api.V1BotMarkdown = BotMarkdown;
export const useV1InboxSummary: typeof Api.useV1InboxSummary = useInboxSummary;
export const setGoat2InboxSource: typeof Api.setGoat2InboxSource = setInboxSource;
export const installGoat2InboxPort: typeof Api.installGoat2InboxPort = installInboxPort;
export const V1SideChatSurface: typeof Api.V1SideChatSurface = SideChatSurface;
export const V1SideChatToggle: typeof Api.V1SideChatToggle = SideChatToggle;
export const V1SideChatCloseConfirm: typeof Api.V1SideChatCloseConfirm = SideChatCloseConfirm;
export const sideChat: typeof Api.sideChat = {
  ...SideChat,
  get sideChatShortcutLabel() {
    return SideChat.getSideChatShortcutLabel();
  },
};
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
export const v1Notifications: typeof Api.v1Notifications = notificationKit;
export const NotificationSettingsScreen: typeof Api.NotificationSettingsScreen = lazy(() => import("./NotificationSettingsScreen.tsx").then((m) => ({ default: m.NotificationSettingsScreen })));
export const AboutSettingsScreen: typeof Api.AboutSettingsScreen = lazy(() => import("./AboutSettingsScreen.tsx").then((m) => ({ default: m.AboutSettingsScreen })));
export const V1FleetScreen: typeof Api.V1FleetScreen = FleetScreen as typeof Api.V1FleetScreen;
export const V1FleetSidebar: typeof Api.V1FleetSidebar = FleetSidebar as typeof Api.V1FleetSidebar;
export const V1UsageScreen: typeof Api.V1UsageScreen = lazy(() => import("./usage/V1UsageScreen.tsx").then((m) => ({ default: m.V1UsageScreen })));
export const V1PullRequestsScreen: typeof Api.V1PullRequestsScreen = lazy(() => import("./forge/V1PullRequestsScreen.tsx").then((m) => ({ default: m.V1PullRequestsScreen })));
export const V1QRCodeSvg: typeof Api.V1QRCodeSvg = QRCodeSvg;

// The host's entries are validated where they enter v1 (toServerProvider decodes with v1's ServerProvider schema),
// so the boundary accepts the plain GOAT 2 shape.
export const installProviderPort: typeof Api.installProviderPort = (port) => installPort(port as ProviderPort | null);
export const AppearanceSettingsScreen: typeof Api.AppearanceSettingsScreen = lazy(() => import("./AppearanceSettingsScreen").then((m) => ({ default: m.AppearanceSettingsScreen })));
export const DeveloperSettingsScreen: typeof Api.DeveloperSettingsScreen = lazy(() => import("./DeveloperSettingsScreen").then((m) => ({ default: m.DeveloperSettingsScreen })));
export const ShortcutsSettingsScreen: typeof Api.ShortcutsSettingsScreen = lazy(() => import("./ShortcutsSettingsScreen").then((m) => ({ default: m.ShortcutsSettingsScreen })));
export const resolveKeybindingCommand: typeof Api.resolveKeybindingCommand = (event, context) =>
  resolveKeybindingCommandFn(
    {
      key: event.key,
      metaKey: event.metaKey,
      ctrlKey: event.ctrlKey,
      altKey: event.altKey,
      shiftKey: event.shiftKey,
      ...(event.code !== undefined ? { code: event.code } : {}),
      ...(event.repeat !== undefined ? { repeat: event.repeat } : {}),
      ...(event.target !== undefined ? { target: event.target } : {}),
      // Keep the AltGr guard (matchesKeybindingShortcut): German AltGr+7 types "{" and must not run Ctrl+Alt+7.
      ...(typeof event.getModifierState === "function"
        ? { getModifierState: (key: "AltGraph") => event.getModifierState?.(key) === true }
        : {}),
    },
    context,
  );
export const isDefaultKeybindingCommand: typeof Api.isDefaultKeybindingCommand = (command) =>
  isDefaultKeybindingCommandFn(command as never);
export const unmodifiedKeybindingCommands: typeof Api.unmodifiedKeybindingCommands = unmodifiedKeybindingCommandsFn;
export const openCommandPalette: typeof Api.openCommandPalette = (detail) => openCommandPaletteBus(detail);
export const initializeAppearance: typeof Api.initializeAppearance = initializeAppearanceFn;
export const connectAppearanceHost: typeof Api.connectAppearanceHost = connectAppearanceHostFn;
export const mountAppearanceGuard: typeof Api.mountAppearanceGuard = mountAppearanceGuardFn;
export const connectKeybindingsHost: typeof Api.connectKeybindingsHost = connectKeybindingsHostFn;
export const V1I18n: typeof Api.V1I18n = I18n;
export const V1TooltipProvider: typeof Api.V1TooltipProvider = RawTooltipProvider;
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
export const GeneralSettingsScreen: typeof Api.GeneralSettingsScreen = GeneralScreen as typeof Api.GeneralSettingsScreen;
export const SkillsMcpSettingsScreen: typeof Api.SkillsMcpSettingsScreen = lazy(() => import("./SkillsMcpSettingsScreen").then((m) => ({ default: m.SkillsMcpSettingsScreen })));
export const DeviceSettingsScreen: typeof Api.DeviceSettingsScreen = lazy(() => import("./device/DeviceSettingsScreen").then((m) => ({ default: m.DeviceSettingsScreen })));
export const StorageSettingsScreen: typeof Api.StorageSettingsScreen = StorageScreen as typeof Api.StorageSettingsScreen;
export const V1ThreadTimeline: typeof Api.V1ThreadTimeline = ThreadTimeline;
export const V1ThreadTerminal: typeof Api.V1ThreadTerminal = ThreadTerminal;
export const useThreadTerminalDrawer: typeof Api.useThreadTerminalDrawer = useTerminalDrawer;
export const V1ThreadRightPanel: typeof Api.V1ThreadRightPanel = ThreadRightPanel as typeof Api.V1ThreadRightPanel;
export const V1StartedThreadCanvas: typeof Api.V1StartedThreadCanvas = StartedThreadCanvas;
export const V1StartedThreadDetailsProvider: typeof Api.V1StartedThreadDetailsProvider = StartedThreadDetailsProvider;
export const V1ThreadDetailsPopover: typeof Api.V1ThreadDetailsPopover = ThreadDetailsPopover;
export const useThreadRightPanel: typeof Api.useThreadRightPanel = useRightPanel;
export const openArtifactInThreadPanel: typeof Api.openArtifactInThreadPanel = openArtifactInPanel;
export const replaceArtifactInThreadPanel: typeof Api.replaceArtifactInThreadPanel = replaceArtifactInPanel;
export const useThreadPanelArtifact: typeof Api.useThreadPanelArtifact = usePanelArtifact;
export const toggleThreadRightPanel: typeof Api.toggleThreadRightPanel = toggleRightPanel;
export const toggleThreadDiffPanel: typeof Api.toggleThreadDiffPanel = toggleDiffPanel;
export const closeThreadRightPanelTab: typeof Api.closeThreadRightPanelTab = closeRightPanelTab;
export const toggleThreadBrowser: typeof Api.toggleThreadBrowser = toggleBrowser;
export const reopenClosedRightPanelView: typeof Api.reopenClosedRightPanelView = reopenClosedView;
export const hasClosedRightPanelViews: typeof Api.hasClosedRightPanelViews = hasClosedViews;
export const V1AgentsDetailsSection: typeof Api.V1AgentsDetailsSection = AgentsDetailsSection;
export const Goat2BrowserHost: typeof Api.Goat2BrowserHost = lazy(() => import("./browser/Goat2BrowserHost.tsx").then((m) => ({ default: m.Goat2BrowserHost })));
export const useV1RequestDock: typeof Api.useV1RequestDock = useRequestDock as typeof Api.useV1RequestDock;

let current: Required<Api.V1Location> = { pathname: "/settings/providers", hash: "", search: {} };
export const setV1Location: typeof Api.setV1Location = (location) => {
  current = { pathname: location.pathname, hash: location.hash ?? "", search: { ...(location.search ?? {}) } };
  setGoat2Location({ ...current, state: {} });
};
export const setV1Navigator: typeof Api.setV1Navigator = (navigate) =>
  setGoat2Navigator((options) => {
    const search =
      typeof options.search === "function" ? options.search(current.search) : options.search ?? (options.to ? {} : current.search);
    navigate({ pathname: options.to ?? current.pathname, hash: options.hash ?? "", search,
      ...(options.to === undefined && options.search === undefined && options.hash !== undefined ? { hashOnly: true } : {}) });
  });

// v1 WorktreeCleanupNotice and WorktreeCleanupPreviewPanel @ 916b5ccc1b2.
export { installCleanupPort, installStorageCleanupSettingsWrite } from "./worktreeCleanup.tsx";
export { connectSnoozeSettings } from "./generalSnoozePrefs";
export { installWorkspaceRestorePort } from "./workspaceRestore";
export { WorkspaceRestoreBanner } from "./WorkspaceRestoreBanner";
export { Goat2WorktreeCleanupPreviewPanel as V1WorktreeCleanupPreviewPanel } from "./worktreeCleanup.tsx";
export { WorktreeCleanupNotice as V1WorktreeCleanupNotice } from "./components/WorktreeCleanupNotice";
export const V1WorktreeSettingsSection: typeof Api.V1WorktreeSettingsSection = WorktreeSettingsSection;

export { installDiskUsagePort } from "./diskUsage";
export const V1DiskUsageSection = DiskUsageSection;
export { DiskPressureNotificationCoordinator as V1DiskPressureNotificationCoordinator } from "./components/DiskPressureNotificationCoordinator";
export const V1WorktreeTableSection = WorktreeTableSection;

// P3-G / S12: Forge GitActionsControl, Thread PR chip, and Pull Requests panel tabs.
export { installForgePort, useForgeCapability } from "./forge/forgePort.ts";
// Lane goat2_pr_presentation_parity S3: GOAT 1's work-row pull request chips on the bot home task rows.
export { BotTaskPullRequestChips as V1BotTaskPullRequestChips, botTaskPullRequestsSpokenLabel } from "./botHome/BotTaskPullRequestChips.tsx";
export { presentWorkerCommand, presentWorkerMcpToolCall } from "./botHome/workerStepTools.ts";

// Computer Use thread status strip, status pill, Esc emergency stop notice/hook, and history receipt rows.
import {
  ThreadComputerUseStrip as ThreadComputerUseStripComp,
  hasActiveComputerUseStrip as hasActiveComputerUseStripFn,
} from "./cua/index.ts";
export const ThreadComputerUseStrip: typeof Api.ThreadComputerUseStrip = ThreadComputerUseStripComp;
export const hasActiveComputerUseStrip: typeof Api.hasActiveComputerUseStrip = hasActiveComputerUseStripFn;
import { DeviceSystemCoordinator as DeviceSystemCoordinatorComp } from "./device/DeviceSystemCoordinator.tsx";
export const DeviceSystemCoordinator: typeof Api.DeviceSystemCoordinator = DeviceSystemCoordinatorComp;
import { ComputerUseEmergencyStopCoordinator as ComputerUseEmergencyStopCoordinatorComp } from "./preview-sessions/ComputerUseEmergencyStopCoordinator.tsx";
export const ComputerUseEmergencyStopCoordinator: typeof Api.ComputerUseEmergencyStopCoordinator = ComputerUseEmergencyStopCoordinatorComp;
import { RemoteViewerIndicator as RemoteViewerIndicatorComp } from "./preview-sessions/RemoteViewerIndicator.tsx";
export const RemoteViewerIndicator: typeof Api.RemoteViewerIndicator = RemoteViewerIndicatorComp;

import { SoftDeletedThreadsShelf as SoftDeletedThreadsShelfComp } from "./sidebar/SoftDeletedThreadsShelf.tsx";
import {
  notifyDeleteReceiptsChanged as notifyDeleteReceiptsChangedFn,
  showThreadDeletedUndoToast as showThreadDeletedUndoToastFn,
  subscribeDeleteReceiptsChanged as subscribeDeleteReceiptsChangedFn,
} from "./sidebar/threadDeleteUndoToast.ts";
import { ProviderUpdatesAction as ProviderUpdatesActionComp } from "./components/ProviderUpdatesAction.tsx";
export const V1SoftDeletedThreadsShelf: typeof Api.V1SoftDeletedThreadsShelf = SoftDeletedThreadsShelfComp;
export const showThreadDeletedUndoToast: typeof Api.showThreadDeletedUndoToast = showThreadDeletedUndoToastFn;
export const notifyDeleteReceiptsChanged: typeof Api.notifyDeleteReceiptsChanged = notifyDeleteReceiptsChangedFn;
export const subscribeDeleteReceiptsChanged: typeof Api.subscribeDeleteReceiptsChanged = subscribeDeleteReceiptsChangedFn;
export const ProviderUpdatesAction: typeof Api.ProviderUpdatesAction = ProviderUpdatesActionComp;
import { RailHostPressureWarning as RailHostPressureWarningComp } from "./RailHostPressureWarning.tsx";
export const RailHostPressureWarning: typeof Api.RailHostPressureWarning = RailHostPressureWarningComp;

import { ComposerQueuedMessages as ComposerQueuedMessagesComp } from "./composer/ComposerQueuedMessages.tsx";
import { ThreadComposerBannerStack as ThreadComposerBannerStackComp } from "./composer/ThreadComposerBannerStack.tsx";
import { deriveStopAgentsTargetsForChildren as deriveStopAgentsTargetsForChildrenFn, pendingBackgroundWorkHoldsTurn as pendingBackgroundWorkHoldsTurnFn, stopParentBackgroundWork as stopParentBackgroundWorkFn } from "./composer/threadComposerBanners.ts";
import { cardActiveRun as cardActiveRunFn } from "./timeline/timelineHelpers.tsx";
export const V1QueuedMessagesBanner: typeof Api.V1QueuedMessagesBanner = ComposerQueuedMessagesComp;
export const V1ThreadComposerBannerStack: typeof Api.V1ThreadComposerBannerStack = ThreadComposerBannerStackComp;
export const deriveStopAgentsTargetsForChildren: typeof Api.deriveStopAgentsTargetsForChildren = deriveStopAgentsTargetsForChildrenFn;
export const pendingBackgroundWorkHoldsTurn: typeof Api.pendingBackgroundWorkHoldsTurn = pendingBackgroundWorkHoldsTurnFn;
export const stopParentBackgroundWork: typeof Api.stopParentBackgroundWork = stopParentBackgroundWorkFn;
export const cardActiveRun: typeof Api.cardActiveRun = cardActiveRunFn;

export { startWorkspaceFocus, moveWorkspaceFocus, workspaceAreaProps } from "./lib/workspaceFocus";
export { toggleThreadRightPanelMaximized } from "./rightPanel/rightPanelControls.ts";
export { requestThreadRename } from "./RenameThreadDialog";
export const KeyboardShortcutsDialog: typeof Api.KeyboardShortcutsDialog = ShortcutsDialog;
export {
  closeShortcutsHelp,
  openShortcutsHelp,
  toggleShortcutsHelp,
  useShortcutsHelpOpen,
} from "./shortcutsHelpStore.ts";

// PART_HOT W4 §6 W3-W6: what single GOAT 2 callers and their tests took from seam files by path.
import { openPaletteProject as openPaletteProjectFn } from "./palette/openPaletteProject.ts";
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
import {
  DesktopRestartCoordinator as DesktopRestartCoordinatorComp,
  RestartActiveWorkDialog as RestartActiveWorkDialogComp,
  RestartProgressOverlay as RestartProgressOverlayComp,
  UpdateRecoveryBanner as UpdateRecoveryBannerComp,
  showUpdateAppliedToast as showUpdateAppliedToastFn,
} from "./updates/RestartCoordinators.tsx";
import { useNavigate as useV1NavigateFn } from "./npm-shims/tanstack-react-router";
export const openPaletteProject: typeof Api.openPaletteProject = openPaletteProjectFn;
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
export const DesktopRestartCoordinator: typeof Api.DesktopRestartCoordinator = DesktopRestartCoordinatorComp;
export const RestartActiveWorkDialog: typeof Api.RestartActiveWorkDialog = RestartActiveWorkDialogComp;
export const RestartProgressOverlay: typeof Api.RestartProgressOverlay = RestartProgressOverlayComp;
export const UpdateRecoveryBanner: typeof Api.UpdateRecoveryBanner = UpdateRecoveryBannerComp;
export const showUpdateAppliedToast: typeof Api.showUpdateAppliedToast = showUpdateAppliedToastFn;
export const useV1Navigate: typeof Api.useV1Navigate = useV1NavigateFn;
