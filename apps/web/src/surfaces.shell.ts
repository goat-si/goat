// The shell seam (P14-5 entry diet, devlog 2026-12-13-p14-5-web-entry-bundle-diet): the part of the surfaces barrel
// that modules in the entry closure use (main.tsx, the app root, the workspace frame, its top bar and rail, the
// shortcut dispatcher, the shell coordinators and notifications). Each export is defined here once; surfaces.ts
// re-exports it by name, so a deferred surface, the V1 location and every lazy object stay one object for both. Entry
// modules import this file, never surfaces.ts (entryIsolation.ts), so the conversation surfaces only the route chunks
// draw (timeline, composer, markdown) leave the entry; surfaces.shell.test.ts proves both hand out the same objects.
import { lazy } from "react";
import type * as Api from "./surfaces.types.ts";
export type { RailMoreDestinationEntry } from "./surfaces.types.ts";
import { mountAppearanceGuard as mountAppearanceGuardFn } from "./appearance/AppearanceGuard.tsx";
import { deferredSurface, preloadWhenIdle } from "./deferredSurface.ts";
import { deferredDialog } from "./deferredDialog.ts";
import type { KeyboardShortcutsDialogProps } from "./KeyboardShortcutsDialog.tsx";
import { closeShortcutsHelp as closeShortcutsHelpFn } from "./shortcutsHelpStore.ts";
import { ExpandedImageDialog as DeferredExpandedImageDialog } from "./deferredExpandedImageDialog.ts";
import { HelpDocsDialog as DeferredHelpDocsDialog, ReportProblemDialog as DeferredReportProblemDialog } from "./help/deferredHelpDialogs.ts";
import { RouteSuspenseFallback } from "./components/RouteSuspenseFallback.tsx";
import { FleetScreenPending } from "./fleet/FleetScreenPending.tsx";
import { InboxSidebarPending } from "./inbox/InboxSidebarLoading.tsx";
import { RightPanelLoadFailed } from "./rightPanel/RightPanelLoadFailed.tsx";
import { featureSlotHost } from "./feature-slots/FeatureSlot.tsx";
import { OpenCommandPaletteDialog } from "./components/CommandPalette.tsx";
import { DeferredPersistentThreadTerminalDrawer, DeferredPersistentThreadTerminalPanel } from "./terminal/deferredThreadTerminals.tsx";
import { SidebarOrganizePanel } from "./sidebar/deferredOrganizePanel.ts";
import { ProjectScriptEditorDialog as DeferredProjectScriptEditorDialog } from "./deferredProjectScriptEditorDialog.ts";
import { DeferredLinkPullRequestDialog } from "./forge/deferredLinkPullRequestDialog.tsx";
import { ModelPicker as DeferredModelPicker } from "./providers/deferredModelPicker.ts";
import { ThreadRateLimitRecovery as DeferredRateLimitBar } from "./providers/deferredRateLimitRecovery.ts";
import { SecretRequestCard } from "./secrets/deferredSecretRequestCard.tsx";
import { ProactiveBriefingCard } from "./bot-home/deferredProactiveBriefingCard.tsx";
import { DeferredComposerSecretTray } from "./composer/deferredComposerSecretTray.ts";
import { DeferredAccountJoinDock } from "./onboarding/deferredAccountJoinDock.tsx";
import { DeferredCodeJoinDock } from "./onboarding/deferredCodeJoinDock.tsx";
import { imageCompression } from "./deferredImageCompression.ts";
import { DeferredPreviewSessionStack } from "./preview-sessions/deferredPreviewSessionStack.ts";
import { composerDraftKeyForThread, setComposerDraftText } from "./composer/composerDraftStore.ts";
import { toastManager } from "./components/ui/toast";
import { copyThreadReference } from "./lib/copyThreadReference";
import { hasFavoriteEditorBridge as hasFavoriteEditorBridgeFn, openPathInFavoriteEditor as openPathInFavoriteEditorFn } from "./editorPreferences";
import { readLocalApi } from "./localApi";
import { threadLinkMarkdown } from "./sidebar/threadLinkMarkdown.ts";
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
import { ShellTooltipProvider } from "./components/ui/tooltipConfig.tsx";
import { openCommandPalette as openCommandPaletteBus } from "./commandPaletteBus";
import { openArtifactInThreadPanel as openArtifactInPanel } from "./rightPanel/artifactPanel.ts";
import { closeThreadRightPanelTab as closeRightPanelTab, toggleThreadBrowser as toggleBrowser, toggleThreadDiffPanel as toggleDiffPanel, toggleThreadRightPanel as toggleRightPanel, useThreadRightPanel as useRightPanel } from "./rightPanel/rightPanelControls.ts";
import { hasClosedRightPanelViews as hasClosedViews, reopenClosedRightPanelView as reopenClosedView } from "./rightPanel/reopenClosedTab.ts";
import { RailAccountMenu as AccountMenu } from "./RailAccountMenu.tsx";
import { ThreadTitlebarControls as TitlebarControls, useThreadSidebarWidth as useSidebarWidth } from "./ThreadSidebarTopBar.tsx";
import {
  useSidebarActivityShortcutLabel as useSidebarActivityShortcutLabelHook,
  useSidebarActivityToggle as useSidebarActivityToggleHook,
  useRailJumpShortcutLabels as useRailJumpShortcutLabelsHook,
} from "./components/sidebar/SidebarViewToggles.tsx";
import { SidebarResizeHandle as ResizeHandle } from "./sidebar/SidebarResizeHandle.tsx";
import type { RailMorePopoverProps } from "./sidebar/RailMorePopover.tsx";
import { RailDestinationTooltip as RailTooltip } from "./sidebar/RailDestinationTooltip.tsx";
import {
  isGoat2RailCustomized as isRailCustomized,
  resolveGoat2RailDestinations as resolveRailDests,
} from "./sidebar/railPrefs.ts";
import { usePublishHostProjects as usePublishProjects } from "./newThreadDraft.ts";
import { V1BotFaceForCards as BotFaceForCards, BotFaceDrawing } from "./face/BotFaceV1.tsx";
import { useInboxSummary } from "./inbox/inboxSummary.ts";
import { setGoat2InboxSource as setInboxSource, installGoat2InboxPort as installInboxPort } from "./inbox/source.ts";
import { v1Notifications as notificationKit } from "./notifications.ts";
import { V1AppRootOverlay as AppRootOverlay } from "./V1AppRootOverlay.tsx";
import { confirmWithDialogFallback as confirmDialogFn, isConfirmDialogActive as isConfirmActiveFn } from "./confirmDialog.ts";
import { getClientSettings } from "./hooks/useSettings.ts";
import { DeviceSystemCoordinator as DeviceSystemCoordinatorComp } from "./device/DeviceSystemCoordinator.tsx";
import { ComputerUseEmergencyStopCoordinator as ComputerUseEmergencyStopCoordinatorComp } from "./preview-sessions/ComputerUseEmergencyStopCoordinator.tsx";
import { RemoteViewerIndicator as RemoteViewerIndicatorComp } from "./preview-sessions/RemoteViewerIndicator.tsx";
import { ProviderUpdatesTriggerCore as ProviderUpdatesSidebarActionComp } from "./updates/ProviderUpdatesTrigger.tsx";
import { HostPressureAgents, RailHostPressureWarning as RailHostPressureWarningComp } from "./RailHostPressureWarning.tsx";
import { openPaletteProject as openPaletteProjectFn } from "./palette/openPaletteProject.ts";
import {
  DesktopRestartCoordinator as DesktopRestartCoordinatorComp,
  RestartActiveWorkDialog as RestartActiveWorkDialogComp,
  RestartProgressOverlay as RestartProgressOverlayComp,
  UpdateReadyBanner as UpdateReadyBannerComp,
  UpdateRecoveryBanner as UpdateRecoveryBannerComp,
  showUpdateAppliedToast as showUpdateAppliedToastFn,
} from "./updates/RestartCoordinators.tsx";
import { webT } from "./i18n/index.ts";
export { Alert as V1Alert, AlertDescription as V1AlertDescription } from "./components/ui/alert.tsx";

export const appendArtifactRevisionDraft: typeof Api.appendArtifactRevisionDraft = (threadId, text) => {
  setComposerDraftText(composerDraftKeyForThread(threadId), (existing) => existing.trim() ? existing + "\n\n" + text : text);
};
export const shortcutActionToast: typeof Api.shortcutActionToast = (type, title, description) => { toastManager.add({ type, title, ...(description ? { description } : {}) }); };
export const remoteReadToast: typeof Api.remoteReadToast = (message) => { toastManager.add({ type: "info", title: message }); };
export const copyThreadReferenceMarkdown: typeof Api.copyThreadReferenceMarkdown = (card) => {
  const safeCard = card.title.trim().length > 0 ? card : { ...card, title: "Thread" };
  return copyThreadReference({
    kind: "thread",
    value: threadLinkMarkdown(safeCard),
    clipboardTarget: "thread",
    successTitle: webT("sidebar.copied.thread"),
    failureTitle: webT("sidebar.copied.threadFailed"),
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

// P4-C entry split: surfaces the first frame does not need load as their own chunks (deferredSurface.ts), each inside
// its own Suspense; preloadDeferredSurfaces fetches them once the page is idle after the first frame.
// The right panel mounts in every thread view: a chunk that failed to load shows in the panel, never in the thread.
const ThreadRightPanel = deferredSurface(() => import("./rightPanel/V1ThreadRightPanel.tsx").then((m) => m.V1ThreadRightPanel), { failed: RightPanelLoadFailed });
const FleetScreen = deferredSurface(() => import("./fleet/FleetScreen.tsx").then((m) => m.FleetScreen), { pending: FleetScreenPending, reloadGuard: "fleet-screen" });
const FleetSidebar = deferredSurface(() => import("./fleet/FleetScreen.tsx").then((m) => m.FleetSidebar), { reloadGuard: "fleet-sidebar" });
const InboxScreen = deferredSurface(() => import("./inbox/InboxScreen.tsx").then((m) => m.InboxScreen), { reloadGuard: "inbox-screen" });
const InboxSidebar = deferredSurface(() => import("./inbox/InboxScreen.tsx").then((m) => m.InboxSidebar), { pending: InboxSidebarPending, reloadGuard: "inbox-sidebar" });
const InboxDetail = deferredSurface(() => import("./inbox/InboxScreen.tsx").then((m) => m.InboxDetail), { pending: RouteSuspenseFallback, reloadGuard: "inbox-detail" });
const GeneralScreen = deferredSurface(() => import("./GeneralSettingsScreen").then((m) => m.GeneralSettingsScreen), { reloadGuard: "general-settings" });
const StorageScreen = deferredSurface(() => import("./StorageSettingsScreen").then((m) => m.StorageSettingsScreen), { reloadGuard: "storage-settings" });
const DiskUsageSection = deferredSurface(() => import("./DiskUsageSection").then((m) => m.V1DiskUsageSection), { reloadGuard: "disk-usage" });
const WorktreeTableSection = deferredSurface(() => import("./WorktreeTableSection").then((m) => m.V1WorktreeTableSection), { reloadGuard: "worktree-table" });
const WorktreeSettingsSection = deferredSurface(() => import("./WorktreeSettingsSection").then((m) => m.V1WorktreeSettingsSection), { reloadGuard: "worktree-settings" });
// P14-4a: the keyboard shortcuts dialog is mounted closed in every workspace, so its own chunk (deferredDialog.ts); closing
// goes through its owner or its store, as the dialog's own close does.
const ShortcutsDialog = deferredDialog<KeyboardShortcutsDialogProps>(
  () => import("./KeyboardShortcutsDialog.tsx").then((m) => m.KeyboardShortcutsDialog),
  (props) => props.open,
  (props) => (props.onOpenChange ? props.onOpenChange(false) : closeShortcutsHelpFn()),
);
// Perf-R6: the open command palette's body (components/CommandPalette.tsx) joins the idle preload so Cmd+K finds it loaded.
// P14-4a: so do the dialogs every workspace mounts closed, so a first open finds them loaded.
// P14-4b: and the terminal drawer and panel (terminal/deferredThreadTerminals.tsx), so a first Cmd+J finds them loaded.
// P15-10: and the feature slot host. P14-5: and the project script editor a thread's details card mounts closed.
// Entry headroom (devlog 2026-12-19-bot-sprint-web-entry-bundle-headroom): and the model chip's picker panel,
// the bar of a thread at its limit, the card of a secret request, and the panel of the sidebar's organize popover.
// Entry headroom (devlog 2026-12-27-mem-sweep-w3-web-desktop): and what only the host, a paste or an attachment brings up.
// Workspace mounts the rail menu only while open. Preload after the first
// frame, with the same retry and dismiss behavior as other shell dialogs.
const MorePopover = deferredDialog<RailMorePopoverProps>(
  () => import("./sidebar/RailMorePopover.tsx").then(m => m.RailMorePopover),
  () => true,
  props => props.onClose(),
);
const DEFERRED_SURFACES = [MorePopover, HostPressureAgents, ThreadRightPanel, FleetScreen, FleetSidebar, InboxScreen, InboxSidebar, InboxDetail, GeneralScreen, StorageScreen, DiskUsageSection, WorktreeTableSection, WorktreeSettingsSection, OpenCommandPaletteDialog, ShortcutsDialog, DeferredHelpDocsDialog, DeferredReportProblemDialog, DeferredExpandedImageDialog, DeferredPersistentThreadTerminalDrawer, DeferredPersistentThreadTerminalPanel, featureSlotHost, DeferredProjectScriptEditorDialog, DeferredLinkPullRequestDialog, DeferredModelPicker, DeferredPreviewSessionStack, DeferredRateLimitBar, SecretRequestCard, SidebarOrganizePanel, ProactiveBriefingCard, DeferredComposerSecretTray, DeferredAccountJoinDock, DeferredCodeJoinDock, imageCompression];
export const preloadDeferredSurfaces: typeof Api.preloadDeferredSurfaces = () => preloadWhenIdle(DEFERRED_SURFACES);
/** Resolves once every deferred surface can render without suspending (tests that render them synchronously). */
export const loadDeferredSurfaces: typeof Api.loadDeferredSurfaces = async () => { await Promise.all(DEFERRED_SURFACES.map((surface) => surface.preload())); };
export const V1ThreadRightPanel: typeof Api.V1ThreadRightPanel = ThreadRightPanel as typeof Api.V1ThreadRightPanel;
export const V1FleetScreen: typeof Api.V1FleetScreen = FleetScreen as typeof Api.V1FleetScreen;
export const V1FleetSidebar: typeof Api.V1FleetSidebar = FleetSidebar as typeof Api.V1FleetSidebar;
export const V1InboxScreen: typeof Api.V1InboxScreen = InboxScreen as typeof Api.V1InboxScreen;
export const V1InboxSidebar: typeof Api.V1InboxSidebar = InboxSidebar as typeof Api.V1InboxSidebar;
export const V1InboxDetail: typeof Api.V1InboxDetail = InboxDetail as typeof Api.V1InboxDetail;
export const GeneralSettingsScreen: typeof Api.GeneralSettingsScreen = GeneralScreen as typeof Api.GeneralSettingsScreen;
export const StorageSettingsScreen: typeof Api.StorageSettingsScreen = StorageScreen as typeof Api.StorageSettingsScreen;
export const V1DiskUsageSection = DiskUsageSection;
export const V1WorktreeTableSection = WorktreeTableSection;
export const V1WorktreeSettingsSection: typeof Api.V1WorktreeSettingsSection = WorktreeSettingsSection;
export const KeyboardShortcutsDialog: typeof Api.KeyboardShortcutsDialog = ShortcutsDialog;
export const Goat2BrowserHost: typeof Api.Goat2BrowserHost = lazy(() => import("./browser/Goat2BrowserHost.tsx").then((m) => ({ default: m.Goat2BrowserHost })));

export const V1Boundary: typeof Api.V1Boundary = Boundary;
export const V1AppRootOverlay: typeof Api.V1AppRootOverlay = AppRootOverlay;
export const confirmDialog: typeof Api.confirmDialog = confirmDialogFn;
export const isConfirmDialogActive: typeof Api.isConfirmDialogActive = isConfirmActiveFn;
export const getThreadConfirmations: typeof Api.getThreadConfirmations = () => {
  const settings = getClientSettings();
  return {
    confirmThreadUnpin: settings.confirmThreadUnpin,
    confirmThreadArchive: settings.confirmThreadArchive,
    confirmThreadDelete: settings.confirmThreadDelete,
  };
};
export const RailAccountMenu: typeof Api.RailAccountMenu = AccountMenu;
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
export { V1CommandPalette } from "./palette/V1CommandPalette.tsx";
export { ProjectCloneToastCoordinator as V1ProjectCloneToastCoordinator } from "./components/ProjectCloneToastCoordinator";
export { setHostProjectClones } from "./state/projectClones";
export { resolveHostThreadSearcher } from "./palette/search.ts";
export const usePublishHostProjects: typeof Api.usePublishHostProjects = usePublishProjects;
export const V1BotFace: typeof Api.V1BotFace = BotFaceForCards;
export const V1BotFaceAt: typeof Api.V1BotFaceAt = BotFaceDrawing;
export const useV1InboxSummary: typeof Api.useV1InboxSummary = useInboxSummary;
export const setGoat2InboxSource: typeof Api.setGoat2InboxSource = setInboxSource;
export const installGoat2InboxPort: typeof Api.installGoat2InboxPort = installInboxPort;
export const v1Notifications: typeof Api.v1Notifications = notificationKit;

// The host's entries are validated where they enter v1 (toServerProvider decodes with v1's ServerProvider schema),
// so the boundary accepts the plain GOAT 2 shape.
export const installProviderPort: typeof Api.installProviderPort = (port) => installPort(port as ProviderPort | null);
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
export const V1TooltipProvider: typeof Api.V1TooltipProvider = ShellTooltipProvider;
export const useThreadRightPanel: typeof Api.useThreadRightPanel = useRightPanel;
export const openArtifactInThreadPanel: typeof Api.openArtifactInThreadPanel = openArtifactInPanel;
export const toggleThreadRightPanel: typeof Api.toggleThreadRightPanel = toggleRightPanel;
export const toggleThreadDiffPanel: typeof Api.toggleThreadDiffPanel = toggleDiffPanel;
export const closeThreadRightPanelTab: typeof Api.closeThreadRightPanelTab = closeRightPanelTab;
export const toggleThreadBrowser: typeof Api.toggleThreadBrowser = toggleBrowser;
export const reopenClosedRightPanelView: typeof Api.reopenClosedRightPanelView = reopenClosedView;
export const hasClosedRightPanelViews: typeof Api.hasClosedRightPanelViews = hasClosedViews;
export { toggleThreadRightPanelMaximized } from "./rightPanel/rightPanelControls.ts";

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
export { installCleanupPort, installStorageCleanupSettingsWrite } from "./worktreeCleanupStore.ts";
export { connectSnoozeSettings } from "./generalSnoozePrefs";
export { installWorkspaceRestorePort } from "./workspaceRestore";
export { WorktreeCleanupNotice as V1WorktreeCleanupNotice } from "./components/WorktreeCleanupNotice";
export { installDiskUsagePort } from "./diskUsage";
export { DiskPressureNotificationCoordinator as V1DiskPressureNotificationCoordinator } from "./components/DiskPressureNotificationCoordinator";
export { useForgeCapability } from "./forge/forgePort.ts";

export const DeviceSystemCoordinator: typeof Api.DeviceSystemCoordinator = DeviceSystemCoordinatorComp;
export const ComputerUseEmergencyStopCoordinator: typeof Api.ComputerUseEmergencyStopCoordinator = ComputerUseEmergencyStopCoordinatorComp;
export const RemoteViewerIndicator: typeof Api.RemoteViewerIndicator = RemoteViewerIndicatorComp;
export const ProviderUpdatesSidebarAction: typeof Api.ProviderUpdatesSidebarAction = ProviderUpdatesSidebarActionComp;
export const RailHostPressureWarning: typeof Api.RailHostPressureWarning = RailHostPressureWarningComp;

export { startWorkspaceFocus, moveWorkspaceFocus } from "./lib/workspaceFocus";
export { requestThreadRename } from "./RenameThreadDialog";
export {
  closeShortcutsHelp,
  openShortcutsHelp,
  toggleShortcutsHelp,
  useShortcutsHelpOpen,
} from "./shortcutsHelpStore.ts";
export const openPaletteProject: typeof Api.openPaletteProject = openPaletteProjectFn;
export const DesktopRestartCoordinator: typeof Api.DesktopRestartCoordinator = DesktopRestartCoordinatorComp;
export const RestartActiveWorkDialog: typeof Api.RestartActiveWorkDialog = RestartActiveWorkDialogComp;
export const RestartProgressOverlay: typeof Api.RestartProgressOverlay = RestartProgressOverlayComp;
export const UpdateReadyBanner: typeof Api.UpdateReadyBanner = UpdateReadyBannerComp;
export const UpdateRecoveryBanner: typeof Api.UpdateRecoveryBanner = UpdateRecoveryBannerComp;
export const showUpdateAppliedToast: typeof Api.showUpdateAppliedToast = showUpdateAppliedToastFn;
