import { useWelcomeBotModel } from "./bot-home/useWelcomeBotModel.ts";
import { Button as ProviderButton } from "./providers/ui.tsx";
import { startWorkspaceFocus } from "@v1/surfaces";
import { effectiveThreadCwd } from "./host/threadCwd.ts";
import { openPaletteProject } from "./v1/seam/goat2/palette/openPaletteProject.ts";
// GOAT 2 web UI. Layout and every visual value come from the Paper boards through generated parts
// (src/paper/parts.tsx, scripts/paper-parts.py); this file only wires data and interaction.
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import type { RuntimeModeKnown } from "@goat2/contracts-rs";
import { ProviderGlyph } from "@goat2/provider-icons";
import { useV1ProviderCommands } from "@v1/surfaces";
import * as P from "./paper/parts.tsx";
import { RailArtifacts } from "./artifacts/RailArtifacts.tsx";
import { ArtifactsIcon } from "./artifacts/ArtifactIcons.tsx";
import { useArtifactsFeed } from "./artifacts/api.ts";
import { ARTIFACTS_PAGE_PANEL_ID, artifactPanelTab, onOpenInArtifacts } from "./artifacts/navigation.ts";
import { shallowEqual, useClient, useHostContext, useHostSelector, useThread, useThreadView } from "./host/HostProvider.tsx";
import { INITIAL_COMPUTER_USE_STATE } from "./host/client.ts";
import { useDesktopAgentCursor } from "./host/useDesktopAgentCursor.ts";
import { useHostProjects } from "./host/useHostProjects.ts";
import { useComposerDock } from "./requests/useDock.tsx";
import { botRows, type BotRowData, type HostState } from "./host/store.ts";
import { buildPendingTimelineMessages, hasActiveOutboxEntries } from "./host/pendingTimeline.ts";
import { NO_QUEUED, NO_STEERING, useSteerHandoff } from "./host/steerHandoff.ts";
import { remoteThreadContextUnsupportedError, useRemoteThreadContextSupported } from "./host/remoteThreadContextCapability.ts";
import { threadKey } from "./host/threadIdentity.ts";
import type { TurnItem } from "./host/wire.ts";
import { hiddenProps, plannedProps } from "./planned/Planned.tsx";
import { addToRail, moveRailItem, removeFromRail, resetRailPrefs, setRailItemShown, useUi, type UiState, type UiStore } from "./ui-state/uiState.ts";
import { useResponsiveSidebar } from "./ui-state/useNarrowViewport.ts";
import { bindUiHistory } from "./ui-state/history.ts";
import { isImeComposingEvent } from "./ui-state/ime.ts";
import { dispatchDailyShortcut, dispatchForwardedCommand, subscribeModelPickerToggle } from "./ui-state/v1ShortcutsDispatch.ts";
import { resolveV1Navigation } from "./ui-state/v1Navigation.ts";
import { useReadBaselines } from "./threads/useReadBaselines.ts";
import { clock, duration } from "./lib/format.ts";
import { botChatRows } from "./bot-home/botChatRows.ts";
import { BotChatTranscriptLayer, BotReplyChip, useBotChatPolish } from "./bot-home/BotChatPolish.tsx";
import { BotEmptyState, isBotChatEmpty, seedEmptyDraft } from "./bot-home/BotEmptyState.tsx";
import { BotLiveStatusFooter, botDeliveredResultAt, hasActiveBotTool, hasStreamedBotAssistantText } from "./bot-home/BotLiveStatusFooter.tsx";
import { useBotActiveWork } from "./bot-home/botActiveWork.ts";
import { hasVisibleBotChatActivity } from "./bot-home/botChatText.ts";
import { addComposerFolders, notifyFileAttachmentsUnavailable, openArtifactInThreadPanel, useThreadRightPanel, V1ThreadRightPanel } from "@v1/surfaces";
import { Face } from "./bot-home/Face.tsx";
import { BOT_HOME_MACHINES_SETTINGS_PATH } from "./bot-home/BotOverviewComputers.tsx";
import { BotSidebar } from "./bot-home/BotSidebar.tsx";
import { HostConnectHub } from "./bot-home/ConnectHub.tsx";
import { BotInspector } from "./bot-home/BotInspector.tsx";
import { BOT_PANEL_SHEET_SELECTOR, botPanelSheetQuery } from "./bot-home/botPanelLayout.ts";
import { cardNeedsYouCount, needsYouCount } from "./requests/needsYouCount.ts";
import { RAIL_WIDTH, TITLEBAR_INSET_LEFT, TopBar, TopBarTitle } from "./shell/TopBar.tsx";
import { RailThreadsButton } from "./shell/RailThreadsButton.tsx";
import { RailDestinationTooltip } from "./shell/RailDestinationTooltip.tsx";
import { mergeProps } from "@base-ui/react/merge-props";
import { FaceGallery, type RenderFace } from "@goat2/bot-face";
import { ThreadMode, executeReturnToBotAction, sendComputerUseControl } from "./threads/ThreadMode.tsx";
import { QueuedMessages } from "./threads/QueuedMessages.tsx";
import { PressureHoldBanner } from "./threads/PressureHoldBanner.tsx";
import { WorkerPanel } from "./bot-home/WorkerPanel.tsx";
import { SplitThreadDialog } from "./bot-home/SplitThreadDialog.tsx";
import { SplitThreadPane } from "./bot-home/SplitThreadPane.tsx";
import { SplitThreadLayout } from "./bot-home/SplitThreadLayout.tsx";
import { BotPanelDock } from "./bot-home/BotPanelDock.tsx";
import { restoreSplitFocus } from "./bot-home/splitFocus.ts";
import { ThreadNotifications } from "./notifications/ThreadNotifications.tsx";
import { cardActiveRun, pendingBackgroundWorkHoldsTurn, collapseV1CapabilityContextForDraft, ComputerUseEmergencyStopCoordinator, DeviceSystemCoordinator, connectAppearanceHost, connectKeybindingsHost, connectSnoozeSettings, createV1ThreadChipInsertion, expandV1CapabilityChipsForSend, Goat2BrowserHost, hasActiveComputerUseStrip, installProviderPort, installDiskUsagePort, installCleanupPort, installStorageCleanupSettingsWrite, installWorkspaceRestorePort, WorkspaceRestoreBanner, V1WorktreeCleanupNotice, V1DiskPressureNotificationCoordinator, isGoat2RailCustomized, openCommandPalette, ProviderUpdatesAction, RailAccountMenu, RailHostPressureWarning, RailMorePopover, resolveGoat2RailDestinations, resolveHostThreadSearcher, setV1Location, setV1Navigator, SidebarResizeHandle, stopParentBackgroundWork, ThreadComputerUseStrip, toggleThreadRightPanel, useComposerAttachmentUploads, useFollowUpBehavior, useForgeCapability, usePublishHostProjects, useSidebarActivityShortcutLabel, useSidebarActivityToggle, useThreadSidebarWidth, useV1ComposerTriggers, useV1InboxSummary, useV1ThreadComposerState, V1AppRootOverlay, V1ProjectCloneToastCoordinator, setHostProjectClones, V1Boundary, V1BotFaceAt, V1BotMarkdown, V1CommandPalette, V1ComposerEditor, V1ComposerStashBadge, V1ComposerStashMenu, V1ComposerTriggerMenu, V1ThreadComposer, V1ThreadComposerBannerStack, V1ThreadTimeline, type Goat2RailDestinationId, type RailMoreDestinationEntry, type V1ComposerEditorHandle, type V1DroppedThreadContextRef } from "@v1/surfaces";
import { useAgents } from "./agents/useAgents.ts";
import { usePersistentComposerStop } from "./threads/usePersistentComposerStop.ts";
import { ComposerPrimaryActionButton } from "./composer/ComposerPrimaryActionButton.tsx";
import { pullRequestSearchContext } from "./composer/pullRequestSearchContext.ts";
import { ContextUsageRing } from "./threads/ContextUsageRing.tsx";
import { resolveContextWindowFallbackMaxTokens, resolveContextWindowModelDisplayName } from "./threads/contextWindowCatalog.ts";
import { useManualCompaction } from "./threads/useManualCompaction.ts";
import { hasCompactableConversation, isPlainCompactCommand, trimComposerMessage } from "./threads/compactAvailability.ts";
import { deriveStatusBanners, StatusBanners } from "./threads/StatusBanners.tsx";
import { useProviderUsage } from "./agents/useProviderUsage.ts";
import { InboxBridge } from "./inbox/InboxBridge.tsx";
import { DEFAULT_SELECTION, ModelChip, modelChangePending, useBotModelChange, useThreadModelChange, type Selection } from "./providers/ModelChip.tsx";
import { BotChatTabs } from "./bot-home/BotChatTabs.tsx";
import { botNavigationIds, stepBotId } from "./ui-state/botNavigation.ts";
import { activeBotChat, rememberBotChat, useRememberedBotChat } from "./bot-home/botChatTabs.ts";
import { hostProviderPort, type HostProviderPort } from "./providers/hostProviderPort.ts";
import { ProvidersProvider, useProviderEntries } from "./providers/context.tsx";
import { useMachineProviders } from "./providers/machineProviders.ts";
import { setProvidersOpener } from "./providers/navigation.ts";
import { followUpModeOf, followUpSendButtonLabels } from "./host/followUpMode.ts";
import { hasActiveLocalRunningThread, readGoat2DesktopBridge, useDesktopBridges, useLocalKeepAwakeSetting } from "./desktop/useDesktopBridges.ts";
import { appendSnapShotContextToMessage } from "./desktop/snapShot.ts";
import { startTrayMenuFeed } from "./desktop/trayMenuFeed.ts";
import { useDesktopStrings } from "./desktop/useDesktopStrings.ts";
import { ConfirmUpdateWorkspace } from "./desktop/ConfirmUpdateWorkspace.tsx";
import { t as webTForLocale, useWebLocale, useWebT } from "./i18n/index.ts";
import { modShortcutLabel } from "./ui-state/shortcuts.ts";

import { SETTINGS_CHANNELS_PATH, SETTINGS_COMPUTER_USE_PATH, SETTINGS_FLEET_PATH, SETTINGS_GENERAL_PATH, SETTINGS_GOAT_BOT_PATH, SETTINGS_MACHINES_PATH, SETTINGS_MEMORY_PATH, SETTINGS_PROJECTS_GIT_PATH, SETTINGS_PROVIDERS_PATH, withPreservedScope } from "./settings/SettingsMode.tsx";
import { useMemoryDreamReview } from "./settings/memory/useMemoryDreamReview.ts";
import { routineBotOptions } from "./settings/routines/types.ts";
import { RouteSuspenseFallback } from "./components/RouteSuspenseFallback.tsx";
import { hasChunkReloadGuard, LazyRouteBoundary, LazyRouteLoaded, workspaceRecoveryRoute } from "./components/LazyRouteBoundary.tsx";
import { RootErrorBoundary } from "./components/RootErrorBoundary.tsx";
import { DevImportOfferBanner } from "./onboarding/DevImportOfferBanner.tsx";
import { FirstRunIdentityGate } from "./onboarding/FirstRunIdentityGate.tsx";
import { CloudAuthGate, shouldShowCloudAuthGate } from "./auth/CloudAuthGate.tsx";
import {
  configureCloudAccountFakeScene,
  isAuthGateFakeScene,
  useCloudAccountStore,
  type CloudAccountStoreSnapshot,
} from "./auth/cloudAccountClient.ts";
import { configureFleetRuntimeFakeMode } from "./fleet/fleetRuntimeClient.ts";
import { configureRemoteMcpFakeMode } from "./fleet/remoteMcpClient.ts";
import {
  bootstrapHostedAuthIfNeeded,
  DEFAULT_HOSTED_AUTH_ORIGIN,
  signOutHostedAuth,
  startHostedProviderSignIn,
  useHostedAuthStore,
} from "./hosted/hostedAuth.ts";
import {
  configureHostedFakeScene,
  extractAndStripPairingFragment,
  isHostedBrowserOrigin,
  isHostedFakeScene,
  resolveRuntimeSurfaceProfile,
  useHostedWorkspaceStore,
} from "./hosted/hostedRuntime.ts";
import { HostedConnectionPill, HostedHostSwitcher, PrimaryHubOfflineBanner } from "./hosted/HostedConnectionPill.tsx";
import {
  AllHostsOfflineScreen,
  HostedSessionRevokedDialog,
  HostedTierGatedScreen,
} from "./hosted/AllHostsOfflineScreen.tsx";
import { MobileHandoffBanner } from "./hosted/MobileHandoffBanner.tsx";
import { MobileLiteWorkspace } from "./hosted/MobileLiteWorkspace.tsx";
import { CodeJoinGate } from "./onboarding/CodeJoinGate.tsx";
import { CodeJoinDock } from "./onboarding/CodeJoinDock.tsx";
import { useRemoteReadSync } from "./threads/useRemoteReadSync.ts";
import { useBotModelDock } from "./bot-home/BotModelDock.tsx";
import { BotStallDock } from "./bot-home/BotStallDock.tsx";

const SettingsRouteContent = lazy(() => import("./settings/SettingsRouteContent.tsx").then((m) => ({ default: m.SettingsRouteContent })));

const FleetMode = lazy(() => import("./fleet/FleetMode.tsx").then((m) => ({ default: m.FleetMode })));
const InboxMode = lazy(() => import("./inbox/InboxMode.tsx").then((m) => ({ default: m.InboxMode })));
const PullsMode = lazy(() => import("./pulls/PullsMode.tsx").then((m) => ({ default: m.PullsMode })));
const UsageMode = lazy(() => import("./usage/UsageMode.tsx").then((m) => ({ default: m.UsageMode })));
const NewBotDialog = lazy(() => import("./bot-home/NewBot.tsx").then((m) => ({ default: m.NewBotDialog })));
const RoutinesMode = lazy(() => import("./settings/routines/RoutinesMode.tsx").then((m) => ({ default: m.RoutinesMode })));
const ArtifactsMode = lazy(() => import("./artifacts/ArtifactsMode.tsx").then((m) => ({ default: m.ArtifactsMode })));

const btn = (label: string, onClick: () => void, extra: P.El = {}): P.El => ({
  role: "button", tabIndex: 0, "aria-label": label, onClick, onKeyDown: (e) => { if (isImeComposingEvent(e)) return; if (e.key === "Enter" || e.key === " ") { e.preventDefault(); onClick(); } }, ...extra,
});

function railTrigger(original: P.El, trigger: P.El): P.El {
  const { title: _title, ...rest } = original;
  return mergeProps<"div">(trigger, { role: "button", tabIndex: 0, ...rest }) as P.El;
}

/** A rail bot's badge: the open items waiting on the person in its session thread (docs/structure/71 §5, per request). */
const railCount = (r: BotRowData) => (r.card ? cardNeedsYouCount(r.card) : r.state === "needs-you" ? 1 : 0);

export function applyHostedOriginSceneGate(scene: string | null, hostedOrigin = isHostedBrowserOrigin()): string | null {
  if (hostedOrigin) {
    void bootstrapHostedAuthIfNeeded({ hostedOrigin: true });
    extractAndStripPairingFragment();
    return null;
  }
  if (isAuthGateFakeScene(scene)) {
    configureCloudAccountFakeScene(scene);
    configureFleetRuntimeFakeMode(scene === "fleet-unified");
  }
  if (scene === "fleet-remote-mcp") {
    configureFleetRuntimeFakeMode(true);
    configureRemoteMcpFakeMode(true, "active");
  } else if (scene === "fleet-unified") {
    configureRemoteMcpFakeMode(true, "off");
  }
  if (isHostedFakeScene(scene)) {
    configureHostedFakeScene(scene);
  }
  return scene;
}

export function App({ ui: store, scene }: { ui: UiStore; scene: string | null }) {
  useDesktopStrings();
  const effectiveScene = applyHostedOriginSceneGate(scene);
  if (effectiveScene === "2D0-1") return <div style={{ height: "100%", overflow: "auto" }}><FaceGallery renderFace={(face, size, state) => <GalleryFace face={face} size={size} state={state} />} /></div>;
  // The inbox bridge stays mounted in every mode: the rail count and the inbox read it (gap G6).
  // Thread notifications run in every mode too (P5-N; v1 starts them at app start).
  // Built-in browser tabs are hosted once at the app root (P3-B; v1 mounts ElectronBrowserHost at its root): a tab's
  // <webview> keeps its page while its panel tab is hidden or another thread is open.
  // App-root overlays (ToastProvider, AnchoredToastProvider, ConfirmDialogHost) stay mounted across every mode inside
  // a sibling [data-v1] boundary, while a non-DOM context tells sub-screens on render 1 not to mount duplicate toasts.
  return <WithProviders><V1AppRootOverlay><InboxBridge /><NotificationsMount ui={store} /><ProjectCloneMount /><ComputerUseEmergencyStopCoordinator /><DeviceSystemCoordinator />
    {/* v1 routes/__root.tsx:273-274: keep disk and cleanup notices mounted in every mode. */}
    <V1Boundary style={{ display: "contents" }}><V1DiskPressureNotificationCoordinator /><V1WorktreeCleanupNotice /></V1Boundary>
    <V1Boundary data-browser-host-root="" style={{ display: "contents" }}><LazyRouteBoundary route="browser-host"><Suspense fallback={null}><Goat2BrowserHost /><LazyRouteLoaded route="browser-host" /></Suspense></LazyRouteBoundary></V1Boundary>
    <Workspace ui={store} scene={effectiveScene} /></V1AppRootOverlay></WithProviders>;
}

function ProjectCloneMount() {
  const client = useClient();
  // oxlint-disable-next-line goat/react-effect-budget -- bridges the host clone subscription to the app-root coordinator
  useEffect(() => client.watchProjectClones((feed) => setHostProjectClones(feed.clones)), [client]);
  return <V1Boundary style={{ display: "contents" }}><V1ProjectCloneToastCoordinator /></V1Boundary>;
}

/** Thread notifications and the dock badge (the count of what waits on the person, PRD part6/health.md 알림). */
function NotificationsMount({ ui }: { ui: UiStore }) {
  const client = useClient();
  useEffect(() => {
    const bridge = window.goat2Desktop;
    if (bridge) return startTrayMenuFeed(client, ui, bridge);
  }, [client, ui]);
  return <ThreadNotifications ui={ui} />;
}

/** One provider port per host client: the GOAT 2 provider screens read it from context, the lifted v1 seam from
 * installProviderPort (docs/part2/provider-wire.md). */
function WithProviders({ children }: { children: ReactNode }) {
  const client = useClient();
  const [port, setPort] = useState<HostProviderPort | null>(null);
  useEffect(() => {
    const p = hostProviderPort(client);
    installProviderPort(p);
    installDiskUsagePort({ watch: (cb) => client.watchHostStatus(cb) });
    installWorkspaceRestorePort({
      status: (threadId) => client.getThreadWorkspaceStatus(threadId),
      restore: (threadId, mode) => client.restoreThreadWorkspace(threadId, mode),
      isOpen: () => client.getSnapshot().connection === "open",
      subscribeOpen: (listener) => {
        let prev = client.getSnapshot().connection;
        return client.subscribe(() => {
          const next = client.getSnapshot().connection;
          if (next === "open" && prev !== "open") listener();
          prev = next;
        });
      },
    });
    installCleanupPort({
      watch: (cb) => client.watchStorageCleanup(cb),
      respond: async (input) => { const result = await client.respondWorktreeCleanupPreview(input); if (!result.ok) throw new Error(result.error?.message ?? "Worktree cleanup failed."); },
    });
    // P5-U: the snooze menu and Settings > General snooze rows read the host's snooze settings (C5-32).
    const stopSnoozeSettings = connectSnoozeSettings(client);
    // Sync appearance theme mode, palettes, and custom/environment themes with host appearance state (localStorage cache fallback).
    const stopAppearanceHost = connectAppearanceHost(client);
    // P6-K: Settings > Shortcuts saves to this machine's <dataDir>/keybindings.json when the host keeps it.
    const stopKeybindingsHost = connectKeybindingsHost(client);
    installStorageCleanupSettingsWrite(async (patch) => { const result = await client.updateStorageCleanupSettings(patch); if (!result.ok) throw new Error(result.error?.message ?? "Worktree cleanup settings failed."); });
    setPort(p);
    return () => { stopKeybindingsHost(); stopAppearanceHost(); stopSnoozeSettings(); installDiskUsagePort(null); installStorageCleanupSettingsWrite(null); installWorkspaceRestorePort(null); installCleanupPort(null); installProviderPort(null); setPort(null); p.dispose(); };
  }, [client]);
  return <ProvidersProvider port={port}>{children}</ProvidersProvider>;
}

function Workspace({ ui: store, scene }: { ui: UiStore; scene: string | null }) {
  const dreamReview = useMemoryDreamReview();
  const locale = useWebLocale();
  const webT = useWebT();
  const [ui, setUi] = useUi(store);
  // GOAT Artifacts P1-D: "Open in Artifacts" from the thread sidebar, the bot library or a saved visual's toast.
  // oxlint-disable-next-line goat/react-effect-budget -- Subscribes to the module-level open-in-Artifacts requests for the app's lifetime.
  useEffect(() => onOpenInArtifacts((artifact) => { openArtifactInThreadPanel(ARTIFACTS_PAGE_PANEL_ID, artifactPanelTab(artifact)); setUi({ mode: "artifacts" }); }), [setUi]);
  // Back / forward (v1 HistoryNavigationButtons) walk the places the person went (ui-state/history.ts).
  useEffect(() => bindUiHistory(store), [store]);
  // v1 decision inbox summary (gap G6): the rail's Inbox count is the requests waiting on the person.
  const inbox = useV1InboxSummary();
  // PERF-P0-05: the workspace subscribes to what it draws from the cards (bot rows, the needs-you count), never to the
  // cards map itself, so a running thread's card change re-renders the screens that show cards, not the whole app.
  // Card-driven effects (read baselines, remote read marks, desktop bridges) run in WorkspaceCardSync below.
  const rows = useHostSelector((s) => botRows(s.state), botRowsEqual);
  const hostBots = useHostSelector((s) => s.state.bots, Object.is);
  const connection = useHostSelector((s) => s.connection, Object.is);
  const demo = useHostSelector((s) => s.demo, Object.is);
  const client = useClient();
  const { desktop, build, now } = useHostContext();
  const { projects, unavailable: projectsUnavailable } = useHostProjects();
  // Publish host projects at app root so lifted CommandPalette sees them across all modes (bots, threads, fleet, inbox, settings).
  usePublishHostProjects(projects, projectsUnavailable);
  const hostSearcher = useMemo(() => resolveHostThreadSearcher(client), [client]);
  // The model picker's "Open Providers" and "+" (providers/navigation.ts).
  useEffect(() => {
    setProvidersOpener((target) =>
      setUi((s) => ({
        mode: "settings",
        settingsPath: SETTINGS_PROVIDERS_PATH,
        settingsSearch: withPreservedScope(
          s.settingsSearch,
          target.view ? { view: target.view } : target.instanceId ? { instanceId: target.instanceId } : {},
        ),
      })),
    );
    return () => setProvidersOpener(null);
  }, [setUi]);
  // Where lifted v1 code navigates (v1 useNavigate / Link): settings paths open Settings (bare /settings -> General,
  // /settings/connections -> Machines), /projects/<key> opens Projects settings, /fleet opens Fleet, /decisions opens
  // Inbox, and "/<environmentId>/<threadId>" opens the thread (or its bot if it is a bot's home thread).
  const [settingsHash, setSettingsHash] = useState("");
  useEffect(() => {
    setV1Navigator((to) => {
      // Target cleanup can run in a child ref before the v1 location catches up to this render.
      // A hash-only navigation must not route using that potentially stale location.
      const cur = shortcutStateRef.current;
      const patch = resolveV1Navigation(to, { bots: cur.rows, projects: cur.projects });
      if (to.hashOnly) setSettingsHash(to.hash);
      if (patch) {
        setSettingsHash(to.hash ?? "");
        if (patch.mode === "settings") {
          setUi((s) => ({
            ...patch,
            settingsSearch: withPreservedScope(s.settingsSearch, patch.settingsSearch ?? {}),
          }));
        } else {
          setUi(patch);
        }
      }
    });
  }, [setUi]);
  // Where lifted v1 code reads it is (v1 useLocation): the open settings page, so v1 settings parts (page lead, search
  // targets) follow the GOAT 2 frame instead of the seam's default /settings/general.
  const settingsPath = ui.mode === "settings" ? ui.settingsPath ?? SETTINGS_GENERAL_PATH : null;
  const settingsSearch = ui.mode === "settings" ? ui.settingsSearch : undefined;
  useEffect(() => {
    if (settingsPath !== null) {
      setV1Location({ pathname: settingsPath, hash: settingsHash, search: settingsSearch ?? {} });
    }
  }, [settingsPath, settingsSearch, settingsHash]);
  const main = rows.find((r) => r.role === "main") ?? null;
  const selectedBot = rows.find((r) => r.botId === ui.botId) ?? main;
  // Bot chat tabs (#4246): the bot view shows the remembered chat of the bot, its session thread by default.
  const selectedProfile = selectedBot ? hostBots[selectedBot.botId] : undefined;
  const rememberedChat = useRememberedBotChat(selectedBot?.botId ?? "");
  const activeChat = selectedProfile ? activeBotChat(selectedProfile, rememberedChat) : null;
  const tabCard = useHostSelector(
    (s) => (activeChat && selectedProfile && activeChat !== selectedProfile.sessionThreadId ? s.state.cards[activeChat] ?? null : null),
    Object.is,
  );
  const bot: BotRowData | null =
    selectedBot && tabCard ? { ...selectedBot, threadId: tabCard.id, card: tabCard, tabThreadId: tabCard.id } : selectedBot;
  const showBotChatTabs = Boolean(selectedProfile && !selectedBot?.card?.machine && !selectedProfile.archivedAt && (client.botChatTabs() || (selectedProfile.chatTabs?.length ?? 0) > 0));
  const needsCount = rows.filter((r) => railCount(r) > 0).length;
  const [railSearch, setRailSearch] = useState(false);
  const railMoreRef = useRef<HTMLDivElement>(null);
  const [newBot, setNewBot] = useState(scene === "2PU-1" || hasChunkReloadGuard("new-bot"));
  const [splitDialog, setSplitDialog] = useState(false);
  const splitOriginMessage = useRef<string | null>(null);
  const [botDiffThreadId, setBotDiffThreadId] = useState<string | null>(null);
  const [botWorkFocusNonce, setBotWorkFocusNonce] = useState(0);
  const botDiffPanel = useThreadRightPanel(botDiffThreadId);
  const openPalette = useCallback(() => openCommandPalette(), []);

  const toggleDesktopSidebar = useCallback(() => setUi((s) => ({ sidebarOpen: !s.sidebarOpen })), [setUi]);
  const responsiveSidebar = useResponsiveSidebar(ui.sidebarOpen, toggleDesktopSidebar);
  const toggleSidebar = responsiveSidebar.toggle;
  const closeSidebarOverlay = responsiveSidebar.closeOverlay;
  const globalNeedsYouCount = useHostSelector((s) => needsYouCount(Object.values(s.state.cards)), Object.is);
  const sharedSidebarWidth = useThreadSidebarWidth({
    insetLeft: TITLEBAR_INSET_LEFT,
    railWidth: RAIL_WIDTH,
    bellCount: globalNeedsYouCount,
  });
  const modeHasSidebar = ui.mode !== "fleet";
  const toggleDesktopRightPanel = useCallback(() => { setBotDiffThreadId(null); setUi((s) => ({ panelOpen: !s.panelOpen })); }, [setUi]);
  // UX audit R13: the bot's right panel is a sheet below 1024 px, or wherever docking it would leave the chat under 480 px.
  const botPanelQuery = botPanelSheetQuery(responsiveSidebar.inlineOpen && modeHasSidebar ? sharedSidebarWidth.width : 0);
  const responsiveRightPanel = useResponsiveSidebar(ui.panelOpen, toggleDesktopRightPanel, () => setUi({ panelOpen: true }), { query: botPanelQuery, sheetSelector: BOT_PANEL_SHEET_SELECTOR });
  const toggleBotRightPanel = responsiveRightPanel.toggle;
  const closeRightPanelOverlay = responsiveRightPanel.closeOverlay;
  const splitThreadId = ui.splitThreadId;
  const splitPanelOpen = ui.panelOpen;
  const openSplitOverlay = responsiveRightPanel.openOverlay;
  // ratchet-allow react-effect-hooks -- restores/opens the narrow split overlay only when selection, openness or viewport changes.
  useEffect(() => {
    if (splitThreadId && splitPanelOpen) openSplitOverlay();
  }, [splitThreadId, splitPanelOpen, openSplitOverlay]);
  useEffect(() => {
    if (ui.mode !== "bots") closeRightPanelOverlay();
    if (!modeHasSidebar) closeSidebarOverlay();
  }, [closeRightPanelOverlay, closeSidebarOverlay, modeHasSidebar, ui.mode]);
  const sidebarActivity = useSidebarActivityToggle();
  const sidebarActivityShortcutLabel = useSidebarActivityShortcutLabel();
  const sidebarActivityRef = useRef(sidebarActivity);
  sidebarActivityRef.current = sidebarActivity;
  const expandedWithSidebar = responsiveSidebar.inlineOpen && modeHasSidebar;
  // Shortcuts and the palette read the cards when they fire, from the store (the workspace holds no cards).
  const shortcutState = () => ({
    ui,
    rows,
    main,
    bot,
    get cards() { return client.getSnapshot().state.cards; },
    projects,
    rightPanelOpen: responsiveRightPanel.effectiveOpen,
    rightPanelOverlayOpen: responsiveRightPanel.overlayOpen,
  });
  const shortcutStateRef = useRef(shortcutState());
  shortcutStateRef.current = shortcutState();
  useEffect(() => {
    const stopFocus = startWorkspaceFocus();
    const deps = () => ({
      state: shortcutStateRef.current,
      client,
      setUi,
      toggleSidebar: () => {
        const mode = shortcutStateRef.current.ui.mode;
        if (mode !== "fleet") toggleSidebar();
      },
      toggleSidebarActivity: () => {
        void sidebarActivityRef.current.toggleActivity();
      },
      toggleBotRightPanel,
      closeRightPanelOverlay,
    });
    const onKey = (e: KeyboardEvent) => {
      dispatchDailyShortcut(e, deps());
    };
    window.addEventListener("keydown", onKey);
    // Chords pressed in a focused web page reach the app as forwarded menu actions (Goat2BrowserHost asks for them).
    const unsubscribeForwarded = window.goat2Desktop?.onMenuAction?.((command) => {
      dispatchForwardedCommand(command, deps());
    });
    return () => {
      stopFocus();
      window.removeEventListener("keydown", onKey);
      unsubscribeForwarded?.();
    };
  }, [client, closeRightPanelOverlay, setUi, toggleBotRightPanel, toggleSidebar]);

  const lights = desktop ? <div data-no-drag="" style={{ width: 52, height: 12, flexShrink: 0 }} /> : <P.TrafficLights />;
  const openGoatHome = () => setUi({ mode: "bots", botId: "main", panelThreadId: null });
  const toggleSidebarActivity = () => {
    if (shortcutStateRef.current.ui.mode !== "threads") return;
    void sidebarActivity.toggleActivity();
  };
  const toggleModeSidebar = () => {
    if (modeHasSidebar) toggleSidebar();
  };
  const stamp = build ? (
    <span data-build-stamp="" title={webT("app.buildStampTitle", { branch: build.branch, builtAt: build.builtAt })} style={{ color: "var(--goat2-faint, #8F8F8F)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 11, lineHeight: "16px", marginRight: 8, whiteSpace: "nowrap" }}>
      {build.commit.slice(0, 7)}{build.dirty ? "+" : ""} · {build.branch}
    </span>
  ) : demo ? (
    <span data-demo-tag="" title={webT("app.demoTooltip")} style={{ color: "var(--goat2-faint, #8F8F8F)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 11, lineHeight: "16px", marginRight: 8, padding: "0 6px", borderRadius: 4, background: "var(--goat2-surface-muted, #F3F3F3)" }}>{import.meta.env.VITE_GOAT2_COMMIT ? webT("app.demoCommit", { commit: import.meta.env.VITE_GOAT2_COMMIT }) : webT("app.demo")}</span>
  ) : null;
  const hostedSnap = useHostedWorkspaceStore();
  const renderTopBar = (title: ReactNode, actions: ReactNode = stamp, showBell = false) => {
    const mergedActions = hostedSnap.active ? (
      <div style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
        <HostedHostSwitcher hosts={hostedSnap.hosts} activeNodeId={hostedSnap.activeNodeId} />
        <HostedConnectionPill
          path={hostedSnap.path}
          relayHost={hostedSnap.relayHost}
          activeNodeId={hostedSnap.activeNodeId}
        />
        {actions}
      </div>
    ) : actions;
    return (
      <TopBar
        lights={lights}
        sidebarOpen={modeHasSidebar && responsiveSidebar.effectiveOpen}
        sidebarToggleDisabled={!modeHasSidebar}
        expandedWithSidebar={expandedWithSidebar}
        showBell={showBell}
        bellCount={globalNeedsYouCount}
        onToggleSidebar={toggleModeSidebar}
        onOpenGoat={openGoatHome}
        onToggleActivity={toggleSidebarActivity}
        activityActive={sidebarActivity.activityActive}
        activityShortcutLabel={sidebarActivityShortcutLabel}
        title={title}
        actions={mergedActions}
      />
    );
  };
  const botTopBar = renderTopBar(
    bot ? <P.TopTitle face={<Face bot={bot} size={20} live />} name={bot.name} button={{}} /> : null,
    <P.TopActions split={btn(webT("split.open"), () => { splitOriginMessage.current = document.activeElement?.closest<HTMLElement>("[data-message-id]")?.dataset.messageId ?? null; setSplitDialog(true); }, { "data-split-opener": "" })} share={hiddenProps("share")} stamp={stamp}
      panel={btn(webT("nav.toggleRightPanel"), toggleBotRightPanel, { "aria-pressed": responsiveRightPanel.effectiveOpen, "data-active": responsiveRightPanel.effectiveOpen })} />,
  );

  const forgeEnabled = useForgeCapability(client);
  const artifactsFeed = useArtifactsFeed(client);
  // Unknown until host_status answers: kept off the rail so it never flashes in on a host without artifacts.
  const artifactsAvailable = artifactsFeed.known && artifactsFeed.available;
  const resolvedRailDestinations = useMemo(() => {
    const base = resolveGoat2RailDestinations(ui.railPrefs, { pullRequestsSupported: forgeEnabled, artifactsAvailable });
    const explicitlyHidden = ui.railPrefs?.hidden?.includes("scheduled") ?? false;
    return base.map((item) =>
      item.id === "scheduled" && !explicitlyHidden ? { ...item, shown: true } : item,
    );
  }, [artifactsAvailable, forgeEnabled, ui.railPrefs]);
  const railCustomized = useMemo(
    () => isGoat2RailCustomized(ui.railPrefs, { pullRequestsSupported: forgeEnabled, artifactsAvailable }),
    [artifactsAvailable, forgeEnabled, ui.railPrefs],
  );

  const railDestinationMeta = useMemo<Record<Goat2RailDestinationId, {
    label: string;
    live: boolean;
    badgeCount?: number;
    icon: ReactNode;
    onOpen: () => void;
    renderRailItem: (trigger: P.El) => ReactNode;
  }>>(() => ({
    activity: {
      label: webTForLocale("nav.activity", undefined, locale),
      live: false,
      icon: (
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      ),
      onOpen: () => {},
      renderRailItem: (trigger) => <P.RailActivity key="activity" button={railTrigger(plannedProps("activity"), trigger)} />,
    },
    decisions: {
      label: webTForLocale("nav.inbox", undefined, locale),
      live: true,
      badgeCount: inbox.count,
      icon: (
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
          <polyline points="22 12 16 12 14 15 10 15 8 12 2 12" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      ),
      onOpen: () => setUi({ mode: "inbox" }),
      renderRailItem: (trigger) => (
        <div key="decisions" style={{ position: "relative" }} data-rail-inbox="">
          <P.RailInbox button={railTrigger(btn(
            inbox.count > 0
              ? webTForLocale("nav.inboxWaitingAria", { count: inbox.count }, locale)
              : webTForLocale("nav.inbox", undefined, locale),
            () => setUi({ mode: "inbox" }),
            {
              "data-active": ui.mode === "inbox",
              title: inbox.count > 0
                ? webTForLocale("nav.inboxWaitingTitle", { count: inbox.count }, locale)
                : webTForLocale("nav.inbox", undefined, locale),
              ...(ui.mode === "inbox" ? { "aria-current": "page" as const } : {}),
            },
          ), trigger)} />
          {inbox.count > 0 ? <P.RailBadge count={inbox.count} /> : null}
        </div>
      ),
    },
    usage: {
      label: webTForLocale("nav.usage", undefined, locale),
      live: true,
      icon: (
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M5 21v-6" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M12 21V3" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M19 21V9" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      ),
      onOpen: () => setUi({ mode: "usage" }),
      renderRailItem: (trigger) => (
        <P.RailUsage
          key="usage"
          button={railTrigger(btn(
            webTForLocale("nav.usage", undefined, locale),
            () => setUi({ mode: "usage" }),
            {
              "data-active": ui.mode === "usage",
              title: webTForLocale("nav.usageShortcut", { shortcut: modShortcutLabel("U") }, locale),
              ...(ui.mode === "usage" ? { "aria-current": "page" as const } : {}),
            },
          ), trigger)}
        />
      ),
    },
    pullRequests: {
      label: webTForLocale("nav.pulls", undefined, locale),
      live: forgeEnabled,
      icon: (
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
          <circle cx="18" cy="18" r="3" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <circle cx="6" cy="6" r="3" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M13 6h3a2 2 0 0 1 2 2v7" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <line x1="6" x2="6" y1="9" y2="21" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      ),
      onOpen: forgeEnabled ? () => {
        setUi({ mode: "pulls" });
      } : () => {},
      renderRailItem: (trigger) => forgeEnabled ? (
        <P.RailPulls
          key="pullRequests"
          button={railTrigger(btn(
            webTForLocale("nav.pullRequests", undefined, locale),
            () => setUi({ mode: "pulls" }),
            {
              "data-active": ui.mode === "pulls",
              ...(ui.mode === "pulls" ? { "aria-current": "page" as const } : {}),
            },
          ), trigger)}
        />
      ) : <P.RailPulls key="pullRequests" button={railTrigger(plannedProps("pull-requests"), trigger)} />,
    },
    memory: {
      label: webTForLocale("nav.memory", undefined, locale),
      live: true,
      icon: (
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M12 18V5" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M15 13a4.17 4.17 0 0 1-3-4 4.17 4.17 0 0 1-3 4" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M17.598 6.5A3 3 0 1 0 12 5a3 3 0 1 0-5.598 1.5" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M6 18a4 4 0 0 1-2-7.464" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M18 18a4 4 0 0 0 2-7.464" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      ),
      onOpen: () => setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_MEMORY_PATH, settingsSearch: withPreservedScope(s.settingsSearch) })),
      renderRailItem: (trigger) => <P.RailMemory key="memory" button={railTrigger(btn(webTForLocale("nav.memory", undefined, locale), () => setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_MEMORY_PATH, settingsSearch: withPreservedScope(s.settingsSearch) }))), trigger)} />,
    },
    scheduled: {
      label: webTForLocale("nav.routines", undefined, locale),
      live: true,
      icon: (
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M16 14v2.2l1.6 1" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M16 2v4M8 2v4M3 10h5" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <path d="M21 7.5V6a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h3.5" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <circle cx="16" cy="16" r="6" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      ),
      onOpen: () => setUi({ mode: "routines" }),
      renderRailItem: (trigger) => (
        <P.RailRoutines
          key="scheduled"
          button={railTrigger(btn(
            webTForLocale("nav.routines", undefined, locale),
            () => setUi({ mode: "routines" }),
            {
              "data-active": ui.mode === "routines",
              title: webTForLocale("nav.routines", undefined, locale),
              ...(ui.mode === "routines" ? { "aria-current": "page" as const } : {}),
            },
          ), trigger)}
        />
      ),
    },
    fleet: {
      label: webTForLocale("nav.fleet", undefined, locale),
      live: true,
      icon: (
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
          <rect x="2" y="3" width="20" height="8" rx="2" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
          <rect x="2" y="13" width="20" height="8" rx="2" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      ),
      onOpen: () => setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_FLEET_PATH, settingsSearch: withPreservedScope(s.settingsSearch) })),
      renderRailItem: (trigger) => (
        <P.RailMachines
          key="fleet"
          button={railTrigger(btn(
            webTForLocale("nav.fleet", undefined, locale),
            () => setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_FLEET_PATH, settingsSearch: withPreservedScope(s.settingsSearch) })),
            {
              "data-active": ui.mode === "settings" && ui.settingsPath === SETTINGS_FLEET_PATH,
              title: webTForLocale("nav.fleet", undefined, locale),
              ...(ui.mode === "settings" && ui.settingsPath === SETTINGS_FLEET_PATH ? { "aria-current": "page" as const } : {}),
            },
          ), trigger)}
        />
      ),
    },
    artifacts: {
      label: webTForLocale("artifacts.nav", undefined, locale),
      live: artifactsAvailable,
      icon: <span style={{ color: "var(--goat2-muted)", display: "inline-flex" }}><ArtifactsIcon size={14} /></span>,
      onOpen: () => setUi({ mode: "artifacts" }),
      renderRailItem: (trigger) => (
        <RailArtifacts
          key="artifacts"
          button={railTrigger(btn(
            webTForLocale("artifacts.nav", undefined, locale),
            () => setUi({ mode: "artifacts" }),
            {
              "data-active": ui.mode === "artifacts",
              ...(ui.mode === "artifacts" ? { "aria-current": "page" as const } : {}),
            },
          ), trigger)}
        />
      ),
    },
  }), [artifactsAvailable, forgeEnabled, inbox.count, locale, setUi, ui.mode, ui.settingsPath, ui.threadId]);

  const railMoreDestinations = useMemo<RailMoreDestinationEntry[]>(
    () =>
      resolvedRailDestinations.map((entry) => {
        const meta = railDestinationMeta[entry.id];
        return {
          id: entry.id,
          label: meta.label,
          shown: entry.shown,
          live: meta.live,
          ...(meta.badgeCount !== undefined ? { badgeCount: meta.badgeCount } : {}),
          icon: meta.icon,
          onOpen: meta.onOpen,
        };
      }),
    [railDestinationMeta, resolvedRailDestinations],
  );

  const railExtra = ui.railBots.map((id) => rows.find((r) => r.botId === id)).filter((r): r is BotRowData => !!r && r.role !== "main").map((r) => (
    <RailDestinationTooltip key={r.botId} label={r.name}>{(trigger) => <P.RailMainBot face={<Face bot={r} size={17} place="rail" />} badge={railCount(r) > 0 ? <P.RailBadge count={railCount(r)} /> : null}
      button={railTrigger(btn(r.name, () => setUi({ mode: "bots", botId: r.botId, panelThreadId: null }), { "data-active": ui.mode === "bots" && ui.botId === r.botId }), trigger)} />}</RailDestinationTooltip>
  ));
  const rail = (
    <P.Rail
      main={main ? <RailDestinationTooltip label={main.name}>{(trigger) => <P.RailMainBot face={<Face bot={main} size={17} place="rail" />} badge={needsCount > 0 ? <P.RailBadge count={needsCount} /> : null}
        button={railTrigger(btn(main.name, () => setUi({ mode: "bots", botId: main.botId, panelThreadId: null }), { "data-active": ui.mode === "bots" && ui.botId === main.botId }), trigger)} />}</RailDestinationTooltip> : null}
      extra={railExtra}
      home={<RailDestinationTooltip label={webT("nav.threads")}>{(trigger) => <RailThreadsButton active={ui.mode === "threads"} button={{ ...trigger, "aria-label": webT("nav.threads"), onClick: () => setUi({ mode: "threads" }) }} />}</RailDestinationTooltip>}
      more={<div ref={railMoreRef} style={{ position: "relative" }}>
        <RailDestinationTooltip label={webT("nav.moreCustomizeRail")}>{(trigger) => <P.RailMore button={railTrigger(btn(webT("nav.moreCustomizeRail"), () => setRailSearch((v) => !v), { "data-active": railSearch }), trigger)} />}</RailDestinationTooltip>
        {railSearch && (
          <RailMorePopover
            bots={rows.map((r) => ({
              botId: r.botId,
              name: r.name,
              line: r.line,
              role: r.role,
              face: <Face bot={r} size={28} />,
            }))}
            railBots={ui.railBots}
            onPinBot={(id) => setUi((s) => addToRail(s, id))}
            onUnpinBot={(id) => setUi((s) => removeFromRail(s, id))}
            destinations={railMoreDestinations}
            onToggleDestination={(id, shown) => setUi((s) => setRailItemShown(s, id, shown))}
            onMoveDestination={(id, delta) => setUi((s) => moveRailItem(s, id, delta))}
            onResetDestinations={() => setUi(() => resetRailPrefs())}
            isCustomized={railCustomized}
            anchorRef={railMoreRef}
            onClose={() => setRailSearch(false)}
          />
        )}
      </div>}
      nav={
        <div
          data-rail-nav-scroll=""
          style={{
            alignItems: "center",
            display: "flex",
            flexDirection: "column",
            flexGrow: 0,
            flexShrink: 1,
            gap: 4,
            marginTop: -4,
            minHeight: 0,
            overflowY: "auto",
            paddingTop: 4,
            scrollbarWidth: "none",
            width: "100%",
          }}
        >
          {resolvedRailDestinations.filter((item) => item.shown).map((item) => (
            <div key={item.id} data-rail-dest={item.id} style={{ display: "contents" }}>
              <RailDestinationTooltip label={item.id === "usage" ? webTForLocale("nav.usageShortcut", { shortcut: modShortcutLabel("U") }, locale) : railDestinationMeta[item.id].label}>{(trigger) => railDestinationMeta[item.id].renderRailItem(trigger)}</RailDestinationTooltip>
            </div>
          ))}
        </div>
      }
      bottom={
        <div data-rail-footer="" style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 4, flexShrink: 0 }}>
        <V1Boundary><RailHostPressureWarning /></V1Boundary>
        <V1Boundary><ProviderUpdatesAction variant="sidebar" autoCheck /></V1Boundary>
        <RailAccountMenu
          active={ui.mode === "settings"}
          build={build ? `${build.commit.slice(0, 7)}${build.dirty ? "+" : ""} · ${build.branch}` : demo ? "Demo" : null}
          settingsPath={ui.settingsPath ?? SETTINGS_GENERAL_PATH}
          onOpen={(path) => setUi((s) => ({ mode: "settings", settingsPath: path, settingsSearch: withPreservedScope(s.settingsSearch) }))}
          onOpenMachines={() => setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_MACHINES_PATH, settingsSearch: withPreservedScope(s.settingsSearch) }))}
        />
        </div>
      }
    />
  );

  const wrapFrameSidebar = (content: ReactNode): ReactNode => {
    if (responsiveSidebar.overlayOpen) {
      return (
        <>
          <div
            data-sidebar-scrim=""
            aria-hidden="true"
            onClick={responsiveSidebar.closeOverlay}
            style={{
              backgroundColor: "var(--goat2-backdrop, #F2F2F3)",
              inset: 0,
              opacity: 0.65,
              position: "absolute",
              zIndex: 35,
            }}
          />
          <div
            data-sidebar-overlay="true"
            data-resizable-sidebar=""
            style={{
              bottom: 0,
              boxShadow: "var(--goat2-shadow-dialog)",
              display: "flex",
              left: 0,
              maxWidth: "calc(100% - 16px)",
              position: "absolute",
              top: 0,
              width: "var(--goat2-sidebar-width, 256px)",
              zIndex: 40,
            }}
          >
            {content}
          </div>
        </>
      );
    }
    if (!responsiveSidebar.inlineOpen) return null;
    return (
      <div data-resizable-sidebar="">
        {content}
        <SidebarResizeHandle
          width={sharedSidebarWidth.width}
          minWidth={sharedSidebarWidth.minWidth}
          maxWidth={sharedSidebarWidth.maxWidth}
          onCommitWidth={sharedSidebarWidth.setWidth}
          onReset={sharedSidebarWidth.resetWidth}
        />
      </div>
    );
  };

  // Leaving a bot chat for a connection or settings flow (PRD v3 A4): the chat becomes the return target, so Settings
  // and Routines show a return control back to it while preserving any active ?scopeMachine=.
  const leaveBotFor = (patch: Partial<UiState>) => {
    responsiveRightPanel.closeOverlay();
    if (responsiveSidebar.overlayOpen) responsiveSidebar.closeOverlay();
    setUi((s) => ({
      ...patch,
      ...(patch.mode === "settings" ? { settingsSearch: withPreservedScope(s.settingsSearch, patch.settingsSearch ?? {}) } : {}),
      returnTo: s.mode === "bots" && bot ? { botId: bot.botId } : s.returnTo ?? null,
    }));
  };
  const sidebar = responsiveSidebar.effectiveOpen
    ? wrapFrameSidebar(
        <BotSidebar
          rows={rows}
          ui={ui}
          setUi={setUi}
          connection={connection}
          onNewBot={() => {
            setNewBot(true);
            if (responsiveSidebar.overlayOpen) responsiveSidebar.closeOverlay();
          }}
          onOpenPalette={() => openPalette()}
          onSelectBot={() => {
            if (responsiveSidebar.overlayOpen) responsiveSidebar.closeOverlay();
          }}
          connectHub={<HostConnectHub
            onOpenComputers={() => leaveBotFor({ mode: "settings", settingsPath: BOT_HOME_MACHINES_SETTINGS_PATH, settingsSearch: {} })}
            onOpenChannels={() => leaveBotFor({ mode: "settings", settingsPath: SETTINGS_CHANNELS_PATH, settingsSearch: {} })} />}
        />,
      )
    : null;
  const closeSplitPane = () => {
    setUi({ splitThreadId: null, panelOpen: false });
    responsiveRightPanel.closeOverlay();
    requestAnimationFrame(() => restoreSplitFocus(splitOriginMessage.current));
  };
  // P1-04.1 (GOAT 1 #3367): the panel stays mounted, in one place in the tree, across the docked/sheet breakpoint, so a
  // typed search or an open tab survives the window crossing it (v1 goatBotLayout.ts:212-246 keeps an open Home open).
  // Narrowing hides an open docked panel instead of covering the chat with its sheet (it is open by default here, unlike
  // v1's Home); opening it shows the sheet as left. Widening with the sheet open docks it.
  const botPanelShown = responsiveRightPanel.effectiveOpen || Boolean(ui.splitThreadId && ui.panelOpen);
  const botPanelKept = (responsiveRightPanel.isNarrow && ui.panelOpen) || responsiveRightPanel.overlayHeld;
  const botRightPanelContent = bot && (botPanelShown || botPanelKept)
    ? (splitThreadId
        ? <WithHostCards render={(cards) => <SplitThreadPane threadId={splitThreadId} cards={cards} onClose={closeSplitPane} onOpen={(id) => { responsiveRightPanel.closeOverlay(); setUi({ mode: "threads", threadId: id, splitThreadId: null, panelOpen: false }); }} onOpenComputerUseSettings={() => setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_COMPUTER_USE_PATH, settingsSearch: withPreservedScope(s.settingsSearch) }))} />} />
        : ui.panelThreadId
        ? <WorkerPanel threadId={ui.panelThreadId} onBack={() => setUi({ panelThreadId: null })} onOpen={() => { responsiveRightPanel.closeOverlay(); setUi((s) => ({ mode: "threads", threadId: s.panelThreadId, panelThreadId: null })); }} />
        : bot.threadId && botDiffThreadId === bot.threadId && botDiffPanel.open
          ? <V1Boundary style={{ display: "flex", flexDirection: "column", height: "100%", minWidth: 0 }}>
              <div style={{ display: "flex", alignItems: "center", padding: "6px 10px", borderBottom: "1px solid var(--goat2-border)", backgroundColor: "var(--goat2-surface)" }}>
                <button type="button" className="goat2-btn goat2-btn--ghost goat2-btn--sm" onClick={() => setBotDiffThreadId(null)}>
                  <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="m15 18-6-6 6-6" /></svg>
                  {webTForLocale("botHome.peekBack", undefined, locale)}
                </button>
              </div>
              <V1ThreadRightPanel threadId={bot.threadId} cwd={effectiveThreadCwd(bot.card)} container={null} />
            </V1Boundary>
          : <BotInspector key={bot.botId} bot={bot} scene={scene} hiddenSuggestions={ui.hiddenBotSuggestions ?? []}
              focusWorkNonce={botWorkFocusNonce}
              onHideSuggestion={(id) => setUi((s) => ({ hiddenBotSuggestions: [...(s.hiddenBotSuggestions ?? []).filter((x) => x !== id), id] }))}
              onOpenTask={(id) => setUi({ panelThreadId: id })}
              onOpenMemory={() => leaveBotFor({ mode: "settings", settingsPath: SETTINGS_MEMORY_PATH, settingsSearch: {} })}
              onEdit={() => leaveBotFor({ mode: "settings", settingsPath: SETTINGS_GOAT_BOT_PATH, settingsSearch: { botId: bot.botId } })}
              onOpenMachines={() => leaveBotFor({ mode: "settings", settingsPath: BOT_HOME_MACHINES_SETTINGS_PATH, settingsSearch: {} })}
              onOpenRoutines={() => leaveBotFor({ mode: "routines", routineDraftBotId: bot.botId })}
              onOpenChannels={() => leaveBotFor({ mode: "settings", settingsPath: SETTINGS_CHANNELS_PATH, settingsSearch: { channel: "slack" } })} />)
    : null;
  const botPanelSheet = botPanelShown && responsiveRightPanel.overlayOpen && !ui.splitThreadId;
  // The docked inspector and worker panel resize by their left edge (#4245); a split thread pane and the turn diff
  // size themselves.
  const botPanelResizable = !botPanelSheet && !splitThreadId && !(bot?.threadId && botDiffThreadId === bot.threadId && botDiffPanel.open);
  const botRightPanel = !botRightPanelContent ? null : (
    <>
      {botPanelSheet ? <div
        data-right-panel-scrim=""
        aria-hidden="true"
        onClick={responsiveRightPanel.closeOverlay}
        style={{
          backgroundColor: "var(--goat2-backdrop, #F2F2F3)",
          inset: 0,
          opacity: 0.65,
          position: "absolute",
          zIndex: 35,
        }}
      /> : null}
      <div
        data-right-panel-overlay={botPanelSheet ? "true" : undefined}
        {...(botPanelSheet && bot ? { role: "dialog", "aria-modal": true, "aria-label": bot.name, tabIndex: -1 } : {})}
        hidden={!botPanelShown}
        style={!botPanelShown ? { display: "none" } : !botPanelSheet ? { display: "contents" } : {
          backgroundColor: "var(--goat2-canvas, #FFFFFF)",
          bottom: 0,
          boxShadow: "var(--goat2-shadow-dialog)",
          display: "flex",
          maxWidth: "calc(100% - 16px)",
          position: "absolute",
          right: 0,
          top: 0,
          zIndex: 40,
        }}
      >
        <BotPanelDock resizable={botPanelResizable}>{botRightPanelContent}</BotPanelDock>
      </div>
    </>
  );
  const mainArea = bot
    ? <SplitThreadLayout split={Boolean(ui.splitThreadId && botRightPanelContent)} onClose={closeSplitPane} chat={<div data-bot-chat-column="" style={{ display: "flex", flexDirection: "column", flex: 1, minWidth: 0, minHeight: 0 }}>{showBotChatTabs && selectedProfile ? <BotChatTabs bot={selectedProfile} activeThreadId={bot.threadId ?? selectedProfile.sessionThreadId} /> : null}<BotChat key={bot.tabThreadId ? `${bot.botId}:${bot.tabThreadId}` : bot.botId} bot={bot} onOpenTask={(id) => { setUi({ splitThreadId: null, panelThreadId: id, panelOpen: true }); responsiveRightPanel.openOverlay(); }} onOpenWork={() => { setBotDiffThreadId(null); setUi({ splitThreadId: null, panelThreadId: null, panelOpen: true }); responsiveRightPanel.openOverlay(); setBotWorkFocusNonce((n) => n + 1); requestAnimationFrame(() => { document.querySelector<HTMLElement>('[data-bot-inspector] [data-inspector-section="tasks"]')?.scrollIntoView({ block: "nearest" }); }); }} onShowTurnDiff={() => { setBotDiffThreadId(bot.threadId); setUi({ splitThreadId: null, panelThreadId: null, panelOpen: true }); responsiveRightPanel.openOverlay(); }} onOpenComputerUseSettings={() => setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_COMPUTER_USE_PATH, settingsSearch: withPreservedScope(s.settingsSearch) }))}
      onOpenBotSettings={() => leaveBotFor({ mode: "settings", settingsPath: SETTINGS_GOAT_BOT_PATH, settingsSearch: { botId: bot.botId } })} onOpenProviderSettings={(instanceId) => leaveBotFor({ mode: "settings", settingsPath: SETTINGS_PROVIDERS_PATH, settingsSearch: { instanceId } })} /></div>} panel={botRightPanel} />
    : <P.Main chat={<Disconnected />} panel={null} />;

  const projectsUnavailableRef = useRef(projectsUnavailable);
  projectsUnavailableRef.current = projectsUnavailable;
  const paletteBots = useMemo(
    () =>
      rows.map((r) => ({
        botId: r.botId,
        name: r.name,
        purpose: r.purpose,
        role: r.role,
        threadId: r.threadId,
      })),
    [rows],
  );
  const activePaletteThreadId = ui.mode === "threads" ? ui.threadId : null;
  const activePaletteCwd =
    useHostSelector((s) => activePaletteThreadId ? effectiveThreadCwd(s.state.cards[activePaletteThreadId]) : null, Object.is);

  const commandPalette = (
    <V1CommandPalette
      browse={async (partialPath, cwd, machine) => {
        const r = await client.command({ type: "browse_directory", partialPath, ...(cwd ? { cwd } : {}), ...(machine ? { machine } : {}) });
        return (r.ok ? r.value?.directoryBrowse : undefined) ?? { error: r.error ?? { message: webT("app.hostRefused") } };
      }}
      cloneProject={async (input) => {
        const result = await client.cloneProject(input);
        const started = result.value?.projectCloneStarted;
        return result.ok && started ? { ok: true, ...started } : { ok: false, ...(result.error?.reason ? { reason: result.error.reason } : {}), error: result.error?.message ?? "Clone did not start." };
      }}
      cancelProjectClone={async (cloneId) => {
        const result = await client.cancelProjectClone(cloneId);
        const action = result.value?.projectCloneAction;
        return result.ok && action ? { ok: true, applied: action.applied } : { ok: false, error: result.error?.message ?? "Clone cancellation failed." };
      }}
      openProjectFolder={(workspaceRoot, options, machine) => openPaletteProject(client, workspaceRoot, options, machine)}
      cards={() => shortcutStateRef.current.cards}
      openThread={(threadId) => setUi({ mode: "threads", threadId })}
      openNewThread={() => setUi({ mode: "threads", threadId: null })}
      openBot={(botId) => setUi({ mode: "bots", botId, panelThreadId: null })}
      stepBot={(direction) => {
        const cur = shortcutStateRef.current;
        const target = stepBotId(botNavigationIds(cur.rows, cur.ui.pinned), cur.ui.mode === "bots" ? cur.ui.botId : null, direction);
        if (target) setUi({ mode: "bots", botId: target, panelThreadId: null });
      }}
      projectsUnavailable={() => projectsUnavailableRef.current}
      searcher={hostSearcher}
      connected={connection === "open"}
      bots={paletteBots}
      cwd={activePaletteCwd}
      activeThreadId={activePaletteThreadId}
      isNewChatOpen={() => shortcutStateRef.current.ui.mode === "threads" && shortcutStateRef.current.ui.threadId === null}
      onToggleRightPanel={() => {
        if (shortcutStateRef.current.ui.mode === "threads") {
          toggleThreadRightPanel(shortcutStateRef.current.ui.threadId);
        } else {
          toggleBotRightPanel();
        }
      }}
    />
  );

  const recoveryRoute = workspaceRecoveryRoute(ui, settingsPath);
  const returnBot = ui.returnTo ? rows.find((r) => r.botId === ui.returnTo?.botId) ?? null : null;
  const routineDraftThreadId = ui.routineDraftBotId ? rows.find((r) => r.botId === ui.routineDraftBotId)?.threadId ?? null : null;
  let screen: ReactNode;
  if (ui.mode === "routines") {
    screen = (
      <LazyRouteBoundary route="routines-content"><Suspense fallback={<P.Frame top={renderTopBar(<TopBarTitle>{webT("nav.routines")}</TopBarTitle>, stamp)} rail={rail} sidebar={null} main={<RouteSuspenseFallback />} />}><RoutinesMode
        top={renderTopBar(<TopBarTitle>{webT("nav.routines")}</TopBarTitle>, stamp)}
        rail={rail}
        wrapSidebar={wrapFrameSidebar}
        bots={routineBotOptions(hostBots)}
        returnBanner={returnBot ? {
          targetId: returnBot.botId,
          label: returnBot.name,
          onReturn: () => setUi({ mode: "bots", botId: returnBot.botId, panelThreadId: null, returnTo: null, returnContext: null }),
          onDismiss: () => setUi({ returnTo: null, returnContext: null }),
        } : null}
        {...(routineDraftThreadId ? { draftBotThreadId: routineDraftThreadId, onDraftDone: () => setUi({ routineDraftBotId: null }) } : {})}
        onOpenThread={(threadId) => {
          const botRow = rows.find((r) => r.threadId === threadId);
          setUi(
            botRow
              ? { mode: "bots", botId: botRow.botId, panelThreadId: null }
              : { mode: "threads", threadId },
          );
        }}
      /><LazyRouteLoaded route="routines-content" /></Suspense></LazyRouteBoundary>
    );
  } else if (ui.mode === "threads") {
    screen = (
      <ThreadMode
        ui={ui}
        setUi={setUi}
        rail={rail}
        lights={desktop ? null : <P.ThreadTrafficLights />}
        stamp={stamp}
        toggleSidebar={toggleSidebar}
        sidebarOpen={responsiveSidebar.effectiveOpen}
        sidebarOverlay={responsiveSidebar.overlayOpen}
        onDismissOverlay={responsiveSidebar.closeOverlay}
        sidebarWidth={sharedSidebarWidth}
        bellCount={globalNeedsYouCount}
        activityActive={sidebarActivity.activityActive}
        onToggleActivity={toggleSidebarActivity}
        activityShortcutLabel={sidebarActivityShortcutLabel}
      />
    );
  } else if (ui.mode === "fleet") {
    screen = (
      <LazyRouteBoundary route="fleet-content"><Suspense fallback={<P.Frame top={renderTopBar(<TopBarTitle>{webT("nav.fleet")}</TopBarTitle>)} rail={rail} sidebar={null} main={<RouteSuspenseFallback />} />}><FleetMode ui={ui} setUi={setUi} rail={rail}
        returnBanner={returnBot ? {
          targetId: returnBot.botId,
          label: returnBot.name,
          onReturn: () => setUi({ mode: "bots", botId: returnBot.botId, panelThreadId: null, returnTo: null, returnContext: null }),
          onDismiss: () => setUi({ returnTo: null, returnContext: null }),
        } : null}
        onDismissOverlay={responsiveSidebar.overlayOpen ? responsiveSidebar.closeOverlay : undefined}
        top={renderTopBar(<TopBarTitle>{webT("nav.fleet")}</TopBarTitle>)} /><LazyRouteLoaded route="fleet-content" /></Suspense></LazyRouteBoundary>
    );
  } else if (ui.mode === "artifacts") {
    screen = (
      <LazyRouteBoundary route="artifacts-content"><Suspense fallback={<P.Frame top={renderTopBar(<TopBarTitle>{webT("artifacts.nav")}</TopBarTitle>, stamp)} rail={rail} sidebar={null} main={<RouteSuspenseFallback />} />}><ArtifactsMode
        top={renderTopBar(<TopBarTitle>{webT("artifacts.nav")}</TopBarTitle>, stamp)}
        rail={rail}
        wrapSidebar={responsiveSidebar.effectiveOpen ? wrapFrameSidebar : null}
        projectTitle={(machine, projectId) => (machine ? null : projects?.find((p) => p.id === projectId)?.title ?? null)}
        now={now}
      /><LazyRouteLoaded route="artifacts-content" /></Suspense></LazyRouteBoundary>
    );
  } else if (ui.mode === "pulls") {
    screen = (
      <LazyRouteBoundary route="pulls-content"><Suspense fallback={<P.Frame top={renderTopBar(<TopBarTitle>{webT("nav.pullRequests")}</TopBarTitle>, stamp)} rail={rail} sidebar={null} main={<RouteSuspenseFallback />} />}><PullsMode rail={rail} top={renderTopBar(<TopBarTitle>{webT("nav.pullRequests")}</TopBarTitle>, stamp)} wrapSidebar={wrapFrameSidebar} projects={projects} projectsUnavailable={projectsUnavailable} onExit={() => setUi({ mode: "threads" })} onOpenSourceControl={() => setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_PROJECTS_GIT_PATH, settingsSearch: withPreservedScope(s.settingsSearch) }))} /><LazyRouteLoaded route="pulls-content" /></Suspense></LazyRouteBoundary>
    );
  } else if (ui.mode === "usage") {
    screen = (
      <LazyRouteBoundary route="usage-content"><Suspense fallback={<P.Frame top={renderTopBar(<TopBarTitle>{webT("nav.usage")}</TopBarTitle>)} rail={rail} sidebar={null} main={<RouteSuspenseFallback />} />}><WithHostCards render={(cards) => <UsageMode setUi={setUi} rail={rail} wrapSidebar={wrapFrameSidebar} cards={cards} bots={rows}
        top={renderTopBar(<TopBarTitle>{webT("nav.usage")}</TopBarTitle>)} />} /><LazyRouteLoaded route="usage-content" /></Suspense></LazyRouteBoundary>
    );
  } else if (ui.mode === "inbox") {
    screen = (
      <LazyRouteBoundary route="inbox-content"><Suspense fallback={<P.Frame top={renderTopBar(<TopBarTitle>{webT("nav.inbox")}</TopBarTitle>, stamp)} rail={rail} sidebar={null} main={<RouteSuspenseFallback />} />}><InboxMode
        top={renderTopBar(<TopBarTitle>{webT("nav.inbox")}</TopBarTitle>, stamp)}
        rail={rail}
        wrapSidebar={responsiveSidebar.effectiveOpen ? wrapFrameSidebar : null}
        onOpenThread={(threadId) => {
          const bot = rows.find((r) => r.threadId === threadId);
          // A bot's chat tab (#4246) opens in its bot, on that tab.
          const tabOwner = bot ? undefined : Object.values(hostBots).find((b) => b.chatTabs?.some((t) => t.threadId === threadId));
          if (tabOwner) rememberBotChat(tabOwner.botId, threadId);
          const botId = bot?.botId ?? tabOwner?.botId;
          setUi(botId ? { mode: "bots", botId, panelThreadId: null } : { mode: "threads", threadId });
        }}
        onOpenComputerUseSettings={() => setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_COMPUTER_USE_PATH, settingsSearch: withPreservedScope(s.settingsSearch) }))}
      /><LazyRouteLoaded route="inbox-content" /></Suspense></LazyRouteBoundary>
    );
  } else if (ui.mode === "settings") {
    screen = <Suspense fallback={<P.Frame top={renderTopBar(<TopBarTitle>{webT("nav.settings")}</TopBarTitle>)} rail={rail} sidebar={null} main={<RouteSuspenseFallback />} />}>
      <WithHostCards render={(cards) => <SettingsRouteContent ui={ui} setUi={setUi} rail={rail} renderTopBar={renderTopBar} responsiveSidebar={responsiveSidebar}
        wrapFrameSidebar={wrapFrameSidebar} settingsHash={settingsHash} setSettingsHash={setSettingsHash} railCustomized={railCustomized}
        rows={rows} cards={cards} memoryReviewPending={dreamReview.proposal !== null} recoveryRoute={recoveryRoute} />} />
    </Suspense>;
  } else {
    screen = (
      <>
        <P.Frame top={botTopBar} rail={rail} sidebar={sidebar} main={mainArea} />
        {splitDialog && <WithHostCards render={(cards) => <SplitThreadDialog cards={cards} currentThreadId={bot?.threadId ?? null} onClose={() => setSplitDialog(false)} onSelect={(id) => { setSplitDialog(false); setBotDiffThreadId(null); setUi({ splitThreadId: id, panelThreadId: null, panelOpen: true }); responsiveRightPanel.openOverlay(); }} />} />}
        {newBot && <LazyRouteBoundary route="new-bot"><Suspense fallback={<RouteSuspenseFallback />}><NewBotDialog onClose={() => setNewBot(false)} onCreated={(botId) => { setNewBot(false); setUi({ mode: "bots", botId, panelThreadId: null, pinSuggestion: botId }); }}
          initial={scene === "2PU-1" ? { name: "Reviewer", purpose: "Reviews every PR before merge and asks me when unsure.", face: { shape: "squircle", color: "goat", goat: true } } : undefined} /><LazyRouteLoaded route="new-bot" /></Suspense></LazyRouteBoundary>}
      </>
    );
  }
  const [authGateDismissed, setAuthGateDismissed] = useState(false);
  const isForcedAuthGate = scene === "auth-gate" || scene === "auth-gate-device" || scene === "auth-gate-waitlist";
  const isHostedLive = isHostedBrowserOrigin() && !isForcedAuthGate && !scene;
  const hostedAuthSnap = useHostedAuthStore();
  const hostedAuthGateSnap: CloudAccountStoreSnapshot | null = !isHostedLive
    ? null
    : hostedAuthSnap.status === "loading"
      ? {
          phase: "loading",
          data: null,
          error: null,
          pendingLogin: null,
          loginExpired: false,
          loginError: null,
          busyAction: null,
          nowMs: Date.now(),
          fakeMode: null,
          skippedLocal: false,
        }
      : hostedAuthSnap.status === "unauthenticated" || hostedAuthSnap.status === "idle"
        ? {
            phase: "ready",
            data: {
              authenticated: false,
              authGateRequired: true,
              status: "anonymous",
              loginUrl: DEFAULT_HOSTED_AUTH_ORIGIN,
              providers: { google: "enabled", github: "disabled" },
              account: null,
              earlyAccess: null,
            },
            error: null,
            pendingLogin: null,
            loginExpired: false,
            loginError: hostedAuthSnap.error,
            busyAction: null,
            nowMs: Date.now(),
            fakeMode: null,
            skippedLocal: false,
          }
        : null;
  const hostedAuthBlocking = hostedAuthGateSnap !== null;
  const hostedTierGated = isHostedLive && hostedAuthSnap.status === "tier_gated";
  const authGateEligible = !isHostedLive && ((!client.getSnapshot().demo && !scene) || isForcedAuthGate);
  const cloudAccountSnap = useCloudAccountStore(authGateEligible);
  const authGateBlocking =
    hostedAuthBlocking ||
    (!authGateDismissed && authGateEligible && shouldShowCloudAuthGate(cloudAccountSnap, isForcedAuthGate));

  const runtimeProfile = resolveRuntimeSurfaceProfile({ isDesktopElectron: desktop });
  const showHostedMobileHandoff =
    hostedSnap.active &&
    hostedSnap.gate === "ready" &&
    (scene === "hosted-mobile-handoff" ||
      (scene !== "hosted-workspace" && runtimeProfile === "web-mobile-lite" && hostedSnap.mobileView === "handoff"));
  const showHostedMobileLite =
    hostedSnap.active &&
    hostedSnap.gate === "ready" &&
    (scene === "hosted-mobile-lite" ||
      (scene !== "hosted-workspace" && runtimeProfile === "web-mobile-lite" && hostedSnap.mobileView === "lite"));
  const hostedFullScreenOverlay: ReactNode = hostedTierGated
    ? <HostedTierGatedScreen activeNodeId={hostedAuthSnap.activeNodeId} />
    : !hostedSnap.active
      ? null
      : hostedSnap.gate === "session_revoked"
        ? (
          <HostedSessionRevokedDialog
            activeNodeId={hostedSnap.activeNodeId}
            onSignInAgain={() => {
              if (isHostedLive) {
                signOutHostedAuth();
              } else {
                setAuthGateDismissed(false);
              }
            }}
          />
        )
        : hostedSnap.gate === "tier_gated"
          ? <HostedTierGatedScreen activeNodeId={hostedSnap.activeNodeId} />
          : hostedSnap.gate === "all_offline"
            ? (
              <AllHostsOfflineScreen
                hosts={hostedSnap.hosts}
                retrying={hostedSnap.retrying}
                {...(isHostedLive ? { onSignOut: () => signOutHostedAuth() } : {})}
              />
            )
            : showHostedMobileHandoff
              ? <MobileHandoffBanner activeNodeId={hostedSnap.activeNodeId} />
              : showHostedMobileLite
                ? (
                  <MobileLiteWorkspace
                    path={hostedSnap.path}
                    relayHost={hostedSnap.relayHost}
                    activeNodeId={hostedSnap.activeNodeId}
                    hosts={hostedSnap.hosts}
                    threads={hostedSnap.liteThreads}
                    approvals={hostedSnap.liteApprovals}
                  />
                )
                : null;
  const workspaceBlocked = authGateBlocking || hostedFullScreenOverlay !== null;

  return (
    <div
      data-desktop={desktop ? "" : undefined}
      data-shell-root=""
      data-shell-sidebar-open={expandedWithSidebar ? "true" : "false"}
      data-sidebar-state={expandedWithSidebar ? "expanded" : "collapsed"}
      data-shell-narrow={responsiveSidebar.isNarrow ? "true" : "false"}
      style={{
        height: "100%",
        ["--goat2-sidebar-width" as string]: `${sharedSidebarWidth.width}px`,
        ["--workspace-titlebar-content-left" as string]: `${sharedSidebarWidth.collapsedInset}px`,
        ["--workspace-collapsed-brand-inline-size" as string]: "0px",
      }}
    >
      <div
        data-shell-workspace=""
        inert={workspaceBlocked}
        aria-hidden={workspaceBlocked || undefined}
        style={{
          height: "100%",
          display: workspaceBlocked ? "none" : hostedSnap.active ? "flex" : undefined,
          flexDirection: hostedSnap.active ? "column" : undefined,
        }}
      >
        {hostedSnap.active && hostedSnap.gate === "ready" ? (
          <PrimaryHubOfflineBanner
            hosts={hostedSnap.hosts}
            activeNodeId={hostedSnap.activeNodeId}
            retrying={hostedSnap.retrying}
          />
        ) : null}
        <div style={hostedSnap.active ? { flex: 1, minHeight: 0, position: "relative" } : { display: "contents" }}>
          {ui.mode === "settings"
            ? <RootErrorBoundary key="settings" route={recoveryRoute}>{screen}<ConfirmUpdateWorkspace /></RootErrorBoundary>
            : <LazyRouteBoundary route={recoveryRoute}>{screen}<LazyRouteLoaded route={recoveryRoute} /><ConfirmUpdateWorkspace /></LazyRouteBoundary>}
        </div>
        {!scene && !isHostedLive ? <DevImportOfferBanner /> : null}
        {!scene && !isHostedLive ? <FirstRunIdentityGate onHome={openGoatHome} /> : null}
        {!scene && !isHostedLive ? <CodeJoinGate /> : null}
        {!scene && !isHostedLive ? <CodeJoinDock /> : null}
        {commandPalette}
      </div>
      {!authGateBlocking && hostedFullScreenOverlay ? (
        <div data-hosted-overlay-scroll="" style={{ height: "100%", overflowY: "auto" }}>
          {hostedFullScreenOverlay}
        </div>
      ) : null}
      {hostedAuthGateSnap ? (
        <CloudAuthGate
          forceVisible
          hideLocalSkip
          snapshotOverride={hostedAuthGateSnap}
          onHostedSignIn={(provider) => startHostedProviderSignIn(provider)}
        />
      ) : authGateEligible && !authGateDismissed ? (
        <CloudAuthGate
          forceVisible={isForcedAuthGate}
          onUnlocked={() => setAuthGateDismissed(true)}
        />
      ) : null}
      <WorkspaceCardSync ui={ui} setUi={setUi} rows={rows} />
      <V1Boundary style={{ display: "contents", ["--workspace-topbar-height" as string]: "28px" }}>
        {sharedSidebarWidth.probe}
      </V1Boundary>
    </div>
  );
}

/** Card-driven workspace effects subscribe to the host directly: thread read baselines (threads/readState.ts), remote threads' read marks sent to the machine that
 * owns them (threads/useRemoteReadSync.ts), and the desktop bridges (deep links, the power-save hold while a local run
 * is active). */
function WorkspaceCardSync({ ui, setUi, rows }: { ui: ReturnType<typeof useUi>[0]; setUi: ReturnType<typeof useUi>[1]; rows: BotRowData[] }) {
  const client = useClient();
  useReadBaselines(ui, setUi);
  useRemoteReadSync(ui.readPositions);
  const tracksPower = Boolean(readGoat2DesktopBridge()?.setPowerSaveBlock);
  const hasRunningLocal = useHostSelector((s) => tracksPower && hasActiveLocalRunningThread(s.state.cards), Object.is);
  const cardsCaughtUp = useHostSelector((s) => s.state.cardsCaughtUp, Object.is);
  const keepAwakeWhileAgentsWork = useLocalKeepAwakeSetting(client, tracksPower);
  useDesktopBridges({
    readCards: () => client.getSnapshot().state.cards,
    hasRunningLocal, rows, activeThreadId: ui.mode === "threads" ? ui.threadId : null, setUi,
    ready: cardsCaughtUp, keepAwakeWhileAgentsWork,
  });
  return null;
}

/** The cards map for a screen that lists cards (usage, settings, the split pane and its picker): it re-renders with the
 * cards, the workspace around it does not. */
function WithHostCards({ render }: { render: (cards: HostState["cards"]) => ReactNode }) {
  const cards = useHostSelector((s) => s.state.cards, Object.is);
  return <>{render(cards)}</>;
}

/** Bot rows are rebuilt for every new cards map; equal rows (same fields, same card objects) keep the previous array. */
function botRowsEqual(a: BotRowData[], b: BotRowData[]): boolean {
  return a.length === b.length && a.every((row, i) => shallowEqual(row, b[i]));
}

function Disconnected() {
  const webT = useWebT();
  const connection = useHostSelector((s) => s.connection, Object.is);
  // P1-01.5: a host that refused this device shows nothing it sent and says why (v1 availability.ts:89).
  const refused = useHostSelector((s) => Boolean(s.accessRefused), Object.is);
  return (
    <div style={{ flex: 1, display: "flex", alignItems: "center", justifyContent: "center", color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 13 }}>
      {refused ? webT("app.deviceRefused") : connection === "open" ? webT("app.loadingBots") : webT("app.disconnectedBots")}
    </div>
  );
}

// ---------------------------------------------------------------- sidebar

// ---------------------------------------------------------------- chat

function BotModelPicker({ bot, running, openRequestNonce, welcome }: { bot: BotRowData; running: boolean; openRequestNonce?: number; welcome: ReturnType<typeof useWelcomeBotModel> }) {
  const client = useClient();
  const profileSelection = useHostSelector((s) => s.state.bots[bot.botId]?.defaultModelSelection, Object.is);
  const botModel = useBotModelChange(
    bot.tabThreadId ? null : bot.botId,
    bot.threadId,
    bot.card?.engine.modelSelection ?? profileSelection,
  );
  // A chat tab (#4246) has its own model: change_thread on the tab, never the bot's default (update_bot).
  const tabModel = useThreadModelChange(bot.tabThreadId ?? null, bot.card?.engine.modelSelection ?? profileSelection);
  const { change, error, selection, applying } = bot.tabThreadId ? tabModel : botModel;
  // A bot whose session runs on another machine: its own machine's catalog, read-only (update_bot and stop_thread here
  // would reach this host, not the bot's machine).
  // update_bot is not thread-scoped and no host forwards it, so this stays read-only even with remoteThreadCommands.
  const machine = bot.card?.machine;
  const machineProviders = useMachineProviders(machine);
  const applySelection = welcome.kind === "needs-choice" || welcome.kind === "preference" || (welcome.kind === "error" && welcome.canChoose)
    ? (next: Selection) => { void welcome.choose(next); }
    : (next: Selection) => { welcome.release(); change?.(next); };
  const handleSwitchNow = change === null || machine || welcome.kind === "loading" || welcome.kind === "saving" || (welcome.kind === "error" && !welcome.canChoose) ? null : (next: Selection) => {
    if (bot.threadId && running) {
      void client.command({ type: "stop_thread", threadId: bot.threadId, ...(machine ? { machine } : {}) }).finally(() => {
        applySelection(next);
      });
      return;
    }
    applySelection(next);
  };
  return (<>
    <ModelChip
      selection={welcome.kind === "needs-choice" || welcome.kind === "loading" || welcome.kind === "error" ? null : welcome.selected ?? selection ?? DEFAULT_SELECTION}
      onChange={machine || welcome.kind === "loading" || welcome.kind === "saving" || (welcome.kind === "error" && !welcome.canChoose) ? null : applySelection}
      onSwitchNow={handleSwitchNow}
      label={bot.name}
      error={welcome.error ?? error}
      applying={applying || welcome.kind === "saving"}
      switchingStopsTurn={running}
      scopeKey={bot.threadId ?? bot.botId}
      locked={null}
      {...(machine ? { entriesOverride: machineProviders.entries, lockedReason: [webTForLocale("modelChip.remoteLocked", { machine: machine.name || machine.nodeId }), machineProviders.error].filter(Boolean).join(" ") } : {})}
      {...(openRequestNonce !== undefined ? { openRequestNonce } : {})}
    />
    {welcome.canRetry ? <ProviderButton onClick={welcome.retry}>{webTForLocale("status.action.retry")}</ProviderButton> : null}
  </>);
}

const BOT_NO_STREAMING: Readonly<Record<string, string>> = {};
const BOT_NO_RUNNING: Readonly<Record<string, TurnItem>> = {};
const BOT_NOOP_RESTORE = () => {};

export function BotChat({ bot, onOpenTask, onOpenWork, onOpenComputerUseSettings, onShowTurnDiff, onOpenBotSettings, onOpenProviderSettings }: { bot: BotRowData; onOpenTask: (id: string) => void; onOpenWork?: () => void; onOpenComputerUseSettings?: () => void; onShowTurnDiff?: () => void; onOpenBotSettings?: () => void; onOpenProviderSettings?: (instanceId: string) => void }) {
  const client = useClient();
  const providerEntries = useProviderEntries();
  const welcome = useWelcomeBotModel(client, bot.botId, bot.role === "main" && !bot.card?.machine);
  const welcomeBlocked = welcome.kind !== "legacy" && welcome.kind !== "ready";
  const snap = useHostSelector((s) => ({
    outbox: s.outbox,
    cards: s.state.cards,
    connection: s.connection,
    everConnected: s.everConnected,
    disconnectCount: s.disconnectCount,
    intentionallyClosed: s.intentionallyClosed,
    demo: s.demo,
  }));
  const botAgentThreadKey = bot.card ? threadKey(bot.card.id, bot.card.machine) : bot.threadId;
  const agents = useAgents(client, botAgentThreadKey);
  const activeWork = useBotActiveWork(botAgentThreadKey);
  const [stoppingBackgroundWork, setStoppingBackgroundWork] = useState(false);
  const thread = useThread(bot.threadId);
  const view = useThreadView(bot.threadId);
  const inputRef = useRef<V1ComposerEditorHandle | null>(null);
  // W3-Chat S2g: message Reply/Copy with a quote chip, table copy, the unread jump pill and the document viewer.
  const polish = useBotChatPolish({ threadId: bot.threadId, lines: view?.lines, resultSeed: view?.botResultSeed, caughtUp: view?.caughtUp === true, focusComposer: () => inputRef.current?.focusAtEnd() });
  const [editing, setEditing] = useState<string | null>(null);
  const [editingDraft, setEditingDraft] = useState("");
  const [queueOpen, setQueueOpen] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [modePending, setModePending] = useState<{ threadId: string; mode: RuntimeModeKnown } | null>(null);
  // ratchet-allow react-effect-hooks -- Clear the optimistic mode after the host acknowledges it or the bot changes.
  useEffect(() => {
    if (modePending && (modePending.threadId !== bot.threadId || modePending.mode === bot.card?.engine.runtimeMode)) setModePending(null);
  }, [modePending, bot.threadId, bot.card?.engine.runtimeMode]);
  const [modelPickerNonce, setModelPickerNonce] = useState(0);
  const [confirmModel, setConfirmModel] = useState<{ alternateModifier?: boolean; draftSignature: string; sendAfter: boolean } | null>(null);
  useEffect(() => subscribeModelPickerToggle(() => { if (document.activeElement?.closest("[data-split-thread-pane]")) return false; setModelPickerNonce((n) => n + 1); return true; }), []);
  const timelinePrompts = useMemo(() => {
    if (!view) return [];
    const out: string[] = [];
    for (const line of view.lines) {
      if (line.type === "item.completed" && isKnownTurnItem(line.item) && line.item.type === "user_message" && line.item.text.trim().length > 0) {
        out.push(collapseV1CapabilityContextForDraft(line.item.text.trim()));
      }
    }
    return out;
  }, [view]);
  // A chat tab (#4246) keeps its own draft; the session thread keeps the bot's draft key from before tabs.
  const botDraftKey = bot.tabThreadId ? `bot:${bot.botId}:${bot.tabThreadId}` : `bot:${bot.botId}`;
  const composer = useV1ThreadComposerState({
    threadId: bot.threadId,
    draftKey: botDraftKey,
    timelinePrompts,
    editorRef: inputRef,
    suspended: editing !== null,
  });
  const draft = composer.draft;
  const setDraft = composer.setDraft;
  const outbox = useMemo(
    () =>
      snap.outbox.filter(
        (e) =>
          (e.target.threadId ? e.target.threadId === bot.threadId : !bot.tabThreadId && e.target.botId === bot.botId) &&
          !thread.acceptedClientRequestIds.has(e.clientRequestId),
      ),
    [snap.outbox, bot.botId, bot.threadId, bot.tabThreadId, thread.acceptedClientRequestIds],
  );
  const uploads = useComposerAttachmentUploads({ threadId: bot.threadId, machine: bot.card?.machine ?? null, draftKey: botDraftKey });
  const draftSignature = () => JSON.stringify([inputRef.current?.getValue() ?? draft, uploads.attachments.map((a) => a.id), composer.contextRecords, composer.largePastes]);
  const latestDraftSignature = useRef(draftSignature);
  latestDraftSignature.current = draftSignature;
  // Needs-you dock (docs/structure/70): the bot's asks are answered in the composer's top drawer, not in the transcript.
  const dock = useComposerDock({
    threadId: bot.threadId,
    ...(bot.card?.machine ? { machine: bot.card.machine } : {}),
    // Kept answers belong to this bot's thread on its machine (its answers still route as before).
    draftScope: bot.threadId && bot.card?.machine ? `${bot.card.machine.nodeId}:${bot.threadId}` : bot.threadId,
    openRequests: thread.openRequests,
    requestItems: thread.requestItems,
    hasOlder: thread.hasOlder,
    draft,
    setDraft,
    suspended: editing !== null,
    botName: bot.name,
    ...(onOpenComputerUseSettings ? { onOpenComputerUseSettings } : {}),
  });
  const locale = useWebLocale();
  const computerUseState = useHostSelector((s) => s.computerUseState ?? INITIAL_COMPUTER_USE_STATE, Object.is);
  const botCursorThreadKey = bot.threadId ? threadKey(bot.threadId, bot.card?.machine) : null;
  const desktopCursor = useDesktopAgentCursor(client, botCursorThreadKey);
  const openHandoffRequestId = useMemo(
    () => thread.openRequests.find((r) => r.kind === "handoff")?.requestId ?? null,
    [thread.openRequests],
  );
  const handleReturnToBot = useCallback(async () => {
    await executeReturnToBotAction({
      cardId: bot.threadId,
      cursorThreadKey: botCursorThreadKey,
      resumeComputerUsePause: dock.resumeComputerUsePause,
      openHandoffRequestId,
      emergencyStopped: computerUseState.emergencyStopped,
      resolveHandoff: (threadId, requestId) =>
        client.command({ type: "resolve_request", threadId, requestId, outcome: "accept", ...(bot.card?.machine ? { machine: bot.card.machine } : {}) }),
      resumeComputerUse: () => sendComputerUseControl(client, "resume", bot.card?.machine),
      clearThreadAgentCursor: (key) => client.clearThreadAgentCursor(key),
      setError,
      translate: (key) => webTForLocale(key, undefined, locale),
    });
  }, [bot.card?.machine, bot.threadId, botCursorThreadKey, client, computerUseState.emergencyStopped, dock.resumeComputerUsePause, locale, openHandoffRequestId]);
  const showCuaStrip = hasActiveComputerUseStrip({
    emergencyStopped: computerUseState.emergencyStopped,
    cursorPhase: desktopCursor?.phase ?? null,
    cursorTargetId: desktopCursor?.targetId ?? null,
    cursorNeedsYou: desktopCursor?.needsYou === true,
    dockState: dock.cuaState,
  });
  const modelSelection = bot.card?.engine.modelSelection ?? DEFAULT_SELECTION;
  const engineProvider = providerEntries?.find((p) => p.instanceId === modelSelection.instanceId) ?? null;
  const contextFallbackMaxTokens = resolveContextWindowFallbackMaxTokens(modelSelection, providerEntries);
  const contextModelName = resolveContextWindowModelDisplayName(modelSelection, providerEntries);
  const activeProvider = providerEntries?.find((p) => p.instanceId === modelSelection.instanceId);
  const activeProviderDriver = activeProvider?.driver ?? null;
  const providerCwd = effectiveThreadCwd(bot.card);
  const workspaceCommands = useV1ProviderCommands(activeProvider, providerCwd);
  const fenced = bot.card?.fenced !== undefined && bot.card?.fenced !== null;
  const compactDisabledReason = !hasCompactableConversation(view, bot.card ?? null) ? webTForLocale(bot.card && bot.card.hasDeliveredConversation === undefined ? "context.historyUnknown" : "context.startBotFirst", undefined, locale)
    : snap.connection !== "open" ? webTForLocale("context.offline", undefined, locale)
    : modelChangePending(bot.threadId ?? `bot:${bot.botId}`) ? webTForLocale("context.waitModel", undefined, locale)
    : editing !== null ? webTForLocale("context.finishEditing", undefined, locale)
    : dock.active !== null ? webTForLocale("context.answerRequest", undefined, locale)
    : fenced ? webTForLocale("context.cannotAccept", undefined, locale)
    : null;
  const compaction = useManualCompaction({ threadId: bot.threadId, provider: engineProvider, disabledReason: compactDisabledReason });
  const triggers = useV1ComposerTriggers({
    cwd: providerCwd,
    ...pullRequestSearchContext(bot.card, null),
    threadId: bot.threadId,
    providers: providerEntries,
    providerDriver: activeProviderDriver,
    providerSlashCommands: workspaceCommands.commands,
    providerSkills: workspaceCommands.skills,
    compactSlashCommandAvailable: Boolean(compaction.onCompact && !compaction.compactDisabled && thread.openRequests.length === 0 && uploads.items.length === 0 && composer.contextRecords.length === 0 && /^\/\S*$/.test(draft)),
    sideChatAvailable: false,
    canFork: false,
    suspended: editing !== null || dock.active === "question" || dock.inputDisabled,
    editorRef: inputRef,
    onOpenModelPicker: () => setModelPickerNonce((n) => n + 1),
    ...(onOpenComputerUseSettings ? { onOpenComputerUseSettings } : {}),
  });
  useEffect(() => {
    if (triggers.open) composer.setStashMenuOpen(false);
  }, [triggers.open, composer.setStashMenuOpen]);
  // Lane C C5-3: the host stopped writing this bot's thread; nothing can be sent until GOAT restarts.
  // P0 "A running thread looks finished": the card's run counts while the loaded log has not caught up (cardActiveRun),
  // as in the bot's timeline, so Stop shows whenever the timeline says Working.
  const cardRun = fenced ? null : cardActiveRun(bot.card, view?.lines ?? []);
  const activeRunId = thread.activeRunId ?? cardRun?.runId ?? null;
  const running = !fenced && (thread.activeRunId !== null || cardRun !== null);
  const effectiveBotCards = bot.card && botAgentThreadKey && !snap.cards[botAgentThreadKey]
    ? { ...snap.cards, [botAgentThreadKey]: bot.card }
    : snap.cards;
  const stopState = usePersistentComposerStop({
    threadKey: botAgentThreadKey,
    rawThreadId: bot.card?.id ?? bot.threadId,
    activeRunId,
    running,
    fenced,
    onStop: () => (bot.threadId ? runCommand({ type: "stop_thread", threadId: bot.threadId, ...(bot.card?.machine ? { machine: bot.card.machine } : {}) }) : Promise.resolve({ ok: false })),
  });
  const handleStopBackgroundWork = async () => {
    if (!bot.card || stoppingBackgroundWork || running || fenced) return;
    setStoppingBackgroundWork(true);
    try {
      await stopParentBackgroundWork({
        parentCard: bot.card,
        cards: effectiveBotCards,
        run: runCommand as Parameters<typeof stopParentBackgroundWork>[0]["run"],
      });
    } finally {
      setStoppingBackgroundWork(false);
    }
  };
  const [goalControlPending, setGoalControlPending] = useState(false);
  const handleGoalControl = async (
    action: import("@goat2/contracts-rs").GoalControlAction,
    failureMessage: string,
  ) => {
    if (!bot.card || !bot.threadId || goalControlPending) return;
    setGoalControlPending(true);
    try {
      const r = await runCommand({
        type: "goal_control",
        threadId: bot.threadId,
        action,
        ...(bot.card.machine ? { machine: bot.card.machine } : {}),
      });
      if (!r.ok) {
        setError(r.error?.message || failureMessage);
      } else {
        setError(null);
      }
    } finally {
      setGoalControlPending(false);
    }
  };
  // A steer on its way into the running turn shows in the timeline with its Steer marker, not in the queue banner
  // (host/steerHandoff.ts).
  const handoff = useSteerHandoff({
    threadKey: bot.threadId,
    queued: bot.threadId && !fenced ? thread.queued : NO_QUEUED,
    steering: bot.threadId && !fenced ? thread.steering : NO_STEERING,
    caughtUp: view?.caughtUp === true,
  });
  const queued = handoff.queued;
  const copyOutboxToComposerRef = useRef<(text: string) => void>(() => {});
  copyOutboxToComposerRef.current = (rawText: string) => {
    const collapsed = collapseV1CapabilityContextForDraft(rawText);
    if (editing !== null) {
      setEditing(null);
      setEditingDraft("");
    }
    dock.onInput(collapsed);
    requestAnimationFrame(() => {
      inputRef.current?.focusAtEnd();
    });
  };
  const pending = useMemo(
    () =>
      buildPendingTimelineMessages({
        starting: thread.starting,
        steering: handoff.steering,
        running,
        outbox,
        fenced,
        connection: snap.connection,
        onRetry: (id) => { if (welcome.isBlocked() || modelChangePending(bot.threadId ?? `bot:${bot.botId}`)) { if (welcome.kind === "preference") setConfirmModel({ draftSignature: latestDraftSignature.current(), sendAfter: false }); else setModelPickerNonce((n) => n + 1); return; } client.resend(id); },
        onCopyToComposer: (o) => copyOutboxToComposerRef.current(o.text),
        onDiscard: (id) => client.discard(id),
      }),
    [outbox, thread.starting, handoff.steering, running, fenced, snap.connection, client, welcomeBlocked, welcome.kind, bot.threadId, bot.botId],
  );
  const hasActiveOutbox = hasActiveOutboxEntries(snap.connection, outbox);
  // The live run already sent its result: the footer stops saying Thinking under the answer (botDeliveredResultAt).
  const viewLines = view?.lines;
  const viewResultSeed = view?.botResultSeed;
  const deliveredResultAt = useMemo(() => botDeliveredResultAt(viewLines, viewResultSeed), [viewLines, viewResultSeed]);
  const providerUsage = useProviderUsage(modelSelection);
  const contextUsage = view?.usage?.usage ?? bot.card?.contextUsage ?? null;
  const statusBanners = useMemo(
    () =>
      deriveStatusBanners({
        connection: snap.connection,
        everConnected: snap.everConnected,
        disconnectCount: snap.disconnectCount,
        intentionallyClosed: snap.intentionallyClosed,
        demo: snap.demo,
        fenced,
        providerUsage,
        lines: view?.lines,
        cardStatus: bot.card?.status ?? null,
        locale,
      }),
    [snap.connection, snap.everConnected, snap.disconnectCount, snap.intentionallyClosed, snap.demo, fenced, providerUsage, view?.lines, bot.card?.status, locale],
  );
  const followUpBehavior = useFollowUpBehavior();
  // S5c-C2: the model/offline dock above the composer and the reply captions (bot-home/BotModelDock.tsx).
  const modelDock = useBotModelDock({ bot, lines: view?.lines, outbox, locale, mode: followUpModeOf(bot.card, { followUpBehavior, running }), onOpenModelPicker: () => setModelPickerNonce((n) => n + 1), onOpenBotSettings, onOpenProviderSettings });
  const remoteThreadContextSupported = useRemoteThreadContextSupported(client);
  const runCommand = async (body: Parameters<typeof client.command>[0]) => {
    setError(null);
    const r = await client.command(body);
    if (!r.ok) setError(r.error?.message ?? "The host did not take this.");
    return r;
  };
  const send = async (options?: { readonly alternateModifier?: boolean; readonly confirmedPreference?: boolean }) => {
    if (fenced) return;
    if (editing && bot.threadId) {
      const rawText = trimComposerMessage(inputRef.current?.getValue() ?? editingDraft);
      if (!rawText) return;
      const text = expandV1CapabilityChipsForSend(rawText);
      const r = await runCommand({ type: "edit_queued", threadId: bot.threadId, inputId: editing, text });
      if (r.ok) { setEditing(null); setEditingDraft(""); }
      return;
    }
    if (welcome.isBlocked() && dock.active !== "question") {
      if (welcome.kind === "preference" && !options?.confirmedPreference) setConfirmModel({ ...(options?.alternateModifier ? { alternateModifier: true } : {}), draftSignature: draftSignature(), sendAfter: true });
      else setModelPickerNonce((n) => n + 1);
      return;
    }
    // B2: while the dock checks the model or the bot's machine is offline, the draft stays in the box (never queued).
    if (modelDock.holdsDraft) return;
    const snapshot = composer.snapshotForSend();
    const unsupportedRemote = remoteThreadContextUnsupportedError(
      snapshot.contextRecords,
      remoteThreadContextSupported,
      locale,
    );
    if (unsupportedRemote) {
      setError(unsupportedRemote);
      return;
    }
    // A question in the dock: Enter answers it (Next question / Submit).
    if (dock.active === "question") { await dock.beforeSend(snapshot.text); return; }
    if (uploads.pending || uploads.hasFailed) return;
    const expanded = trimComposerMessage(composer.buildSubmitPayload(snapshot.text));
    const sentAttachments = uploads.attachments;
    if (isPlainCompactCommand(expanded, sentAttachments, snapshot.contextRecords, activeProviderDriver) && !hasCompactableConversation(view, bot.card ?? null)) {
      setError(webTForLocale(bot.card && bot.card.hasDeliveredConversation === undefined ? "context.historyUnknown" : "context.startBotFirst", undefined, locale));
      return;
    }
    const outgoingText = appendSnapShotContextToMessage(expanded, uploads.items);
    // While a model change is pending the message stays in the composer (sending would race the change); an open
    // approval is declined only when the message really goes out.
    if ((!outgoingText && sentAttachments.length === 0) || modelChangePending(bot.threadId ?? `bot:${bot.botId}`)) return;
    if (!(await dock.beforeSend(outgoingText))) return;
    if (welcome.isBlocked() || modelChangePending(bot.threadId ?? `bot:${bot.botId}`)) return;
    setError(null);
    // The reply chosen when Enter was pressed (this render's), even if the person picks another during the await.
    const quotedReply = polish.reply;
    const sendText = polish.quoteOutgoing(outgoingText, expanded);
    client.sendMessage(
      bot.threadId ? { threadId: bot.threadId, botId: bot.botId } : { botId: bot.botId },
      sendText,
      followUpModeOf(bot.card, {
        followUpBehavior,
        running,
        alternateModifier: options?.alternateModifier,
      }),
      sentAttachments.length > 0 ? sentAttachments : undefined,
      snapshot.contextRecords.length > 0 ? snapshot.contextRecords : undefined,
    );
    polish.afterSend(sendText !== outgoingText ? quotedReply : null);
    // Text typed while the approval was being declined stays.
    if (expanded) composer.recordSent(expanded);
    composer.clearAfterSend(snapshot.text, snapshot.largePastes);
    if (sentAttachments.length > 0) uploads.clearSent(sentAttachments.map((a) => a.id));
  };
  // A live-html visual's follow-up button (goat-viz followUp) sends its prompt to the bot, as the mobile bot chat does
  // (GoatBotScreen.tsx onVisualFollowUp). While the bot cannot take a plain message (no model chosen, a model change
  // pending, the dock holding drafts, a question or approval open in the dock, a queued message being edited) the
  // prompt joins the composer after any text already there, so neither it nor the person's draft is lost.
  const sendVisualFollowUp = ({ prompt }: { readonly prompt: string }) => {
    const text = prompt.trim();
    if (!text || fenced) return;
    if (welcome.isBlocked() || modelDock.holdsDraft || dock.active !== null || editing !== null || modelChangePending(bot.threadId ?? `bot:${bot.botId}`)) {
      const draft = (inputRef.current?.getValue() ?? "").trimEnd();
      if (editing !== null) setEditingDraft(draft ? `${draft}\n${text}` : text);
      else dock.onInput(draft ? `${draft}\n${text}` : text);
      requestAnimationFrame(() => inputRef.current?.focusAtEnd());
      return;
    }
    setError(null);
    client.sendMessage(
      bot.threadId ? { threadId: bot.threadId, botId: bot.botId } : { botId: bot.botId },
      text,
      followUpModeOf(bot.card, { followUpBehavior, running }),
    );
  };

  // Fallback Paper transcript only when the bot has no thread/view yet (e.g. cold offline before first bot thread).
  const fallbackTranscript = () => {
    const items: ReactNode[] = [];
    for (const e of thread.entries) {
      if (e.kind === "user" && e.source === "system") items.push(<P.RoutineLine key={e.key} text={`${e.text} · ${clock(e.at)}`} />);
      else if (e.kind === "user") items.push(<UserBubble key={e.key} text={e.text} />);
      else if (e.kind === "bot") items.push(<P.BotMessage key={e.key} text={<V1BotMarkdown text={e.text} streaming={e.streaming} streamingId={e.key.replace(/^stream-/, "")} />} />);
      // Worker threads (child entries) are tasks: the right panel lists them, the chat never shows task cards (D3/D4).
      else if (e.kind === "ask") {
        items.push(<P.AskedLine key={e.key} text={webTForLocale("botChat.askedPrefix", { summary: e.summary }, locale)} state={"· " + (e.answer ?? webTForLocale("botChat.waitingState", undefined, locale))} />);
      }
    }
    for (const o of outbox) {
      const status =
        o.status === "unconfirmed"
          ? webTForLocale("outbox.unconfirmed", undefined, locale)
          : o.status === "failed"
            ? o.error
              ? `${webTForLocale("outbox.failedPrefix", undefined, locale)} · ${o.error}`
              : webTForLocale("outbox.failedPrefix", undefined, locale)
            : snap.connection === "open"
              ? webTForLocale("outbox.sending", undefined, locale)
              : webTForLocale("outbox.waitingForHost", undefined, locale);
      const label = o.text || (o.attachments?.map((a) => a.name).join(", ") ?? "");
      items.push(
        <P.SentMessage key={o.clientRequestId} text={label} status={status}
          face={o.status === "unconfirmed" || o.status === "failed" ? null : <Face bot={bot} size={12} live reading />}
          actions={o.status === "unconfirmed" || o.status === "failed" ? <>
            <TextButton label={webTForLocale("outbox.retry", undefined, locale)} onClick={() => { if (welcome.isBlocked() || modelChangePending(bot.threadId ?? `bot:${bot.botId}`)) { if (welcome.kind === "preference") setConfirmModel({ draftSignature: latestDraftSignature.current(), sendAfter: false }); else setModelPickerNonce((n) => n + 1); return; } client.resend(o.clientRequestId); }} />
            <TextButton label={webTForLocale("outbox.copyToComposer", undefined, locale)} onClick={() => copyOutboxToComposerRef.current(o.text)} />
            <TextButton label={webTForLocale("outbox.delete", undefined, locale)} onClick={() => client.discard(o.clientRequestId)} />
          </> : null} />,
      );
    }
    return <P.Transcript root={{ "data-transcript": "" }}>{items}</P.Transcript>;
  };

  // Worker threads are listed in the right panel (Tasks), not in the chat (owner 2026-11-30).
  const botThreadId = bot.threadId;
  const startingTurn = !fenced && (thread.starting.length > 0 || hasActiveOutbox);
  // Active Work pill: the bot's running workers, unless the composer's background-work banner (same inputs as
  // V1ThreadComposerBannerStack below) already lists them while the bot is idle: a running worker is a subagent task
  // there, and subagents hold the idle turn, so "holds" is exactly "the banner shows that work".
  const composerShowsBackgroundWork =
    activeWork.length > 0 && bot.card && botAgentThreadKey && view
      ? pendingBackgroundWorkHoldsTurn({ parentThreadId: botAgentThreadKey, cards: effectiveBotCards, parentCard: bot.card, agents: agents.entries, runningItems: fenced ? BOT_NO_RUNNING : view.running, isParentRunning: running, fenced })
      : false;
  const showEmptyState = isBotChatEmpty({
    hasThread: botThreadId !== null,
    caughtUp: view?.caughtUp === true,
    loadingOlder: view?.pageReqId !== null && view?.pageReqId !== undefined,
    hasOlder: thread.hasOlder,
    subscriptionError: view?.subscriptionError ?? null,
    hasVisibleActivity: hasVisibleBotChatActivity(view?.lines, fenced ? BOT_NO_STREAMING : view?.streaming, fenced ? BOT_NO_RUNNING : view?.running),
    running,
    starting: startingTurn,
    outboxCount: outbox.length,
    pendingCount: pending.length,
    openRequestCount: thread.openRequests.length,
    connected: snap.connection === "open",
    everConnected: Boolean(snap.everConnected),
    threadEntryCount: thread.entries.length,
  });
  const emptyStateNode = showEmptyState ? (
    <BotEmptyState
      bot={bot}
      disabled={Boolean(fenced || dock.inputDisabled)}
      onPickPrompt={(prompt) => {
        if (fenced || dock.inputDisabled) return;
        if (editing !== null) {
          setEditing(null);
          setEditingDraft("");
        }
        const current = inputRef.current?.getValue() ?? draft;
        const next = seedEmptyDraft(current, prompt);
        if (next !== current) dock.onInput(next);
        requestAnimationFrame(() => {
          inputRef.current?.focusAtEnd();
        });
      }}
    />
  ) : null;
  const transcript =
    botThreadId && view ? (
      // Scoped strictly to the transcript lane: Paper bot-home shell (header, sidebar, composer) stays outside [data-v1].
      <BotChatTranscriptLayer polish={polish} emptyState={emptyStateNode}>
      <V1Boundary
        data-bot-timeline={botThreadId}
        data-transcript=""
        style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0, width: "100%" }}
      >
        <V1ThreadTimeline
          threadId={botThreadId}
          variant="bot"
          onShowTurnDiff={onShowTurnDiff}
          replyCaptions={modelDock.captions}
          lines={view.lines}
          botResultSeed={view.botResultSeed}
          streaming={fenced ? BOT_NO_STREAMING : view.streaming}
          streamKinds={view.streamKinds}
          running={fenced ? BOT_NO_RUNNING : view.running}
          stopped={fenced}
          cwd={effectiveThreadCwd(bot.card) ?? undefined}
          onOpenThread={onOpenTask}
          isCompacting={compaction.compacting}
          awaitingUser={dock.active === "approval" ? "approval" : dock.active === "question" ? "input" : null}
          awaitingRequestId={dock.activeRequestId}
          history={{ hasOlder: thread.hasOlder, loading: view.pageReqId !== null, error: view.pageError ?? null, onLoadOlder: () => client.readOlder(botThreadId) }}
          pending={pending}
          starting={startingTurn}
          locale={locale}
          rowsFilter={botChatRows}
          onVisualFollowUp={fenced ? undefined : sendVisualFollowUp}
          footer={
            <BotLiveStatusFooter
              fenced={fenced}
              awaitingUser={dock.active !== null || thread.openRequests.length > 0}
              running={running || startingTurn}
              hasActiveTool={hasActiveBotTool(fenced ? BOT_NO_RUNNING : view.running, startingTurn ? null : deliveredResultAt)}
              hasStreamedAssistantText={hasStreamedBotAssistantText(fenced ? BOT_NO_STREAMING : view.streaming, view.streamKinds)}
              resultDelivered={!startingTurn && deliveredResultAt !== null}
              activeWork={activeWork}
              composerShowsBackgroundWork={composerShowsBackgroundWork}
              onOpenTask={onOpenTask}
              onOpenWork={onOpenWork}
            />
          }
        />
      </V1Boundary>
      </BotChatTranscriptLayer>
    ) : emptyStateNode ?? (
      fallbackTranscript()
    );

  const queueBanner =
    queued.length > 0 && bot.threadId ? (
      <QueuedMessages
        key={bot.threadId}
        queued={queued}
        threadId={bot.threadId}
        running={running}
        canPromoteToSteer={bot.card?.canPromoteToSteer}
        run={runCommand}
        editingInputId={editing}
        onCancelEdit={() => {
          setEditing(null);
          setEditingDraft("");
        }}
        expanded={queueOpen}
        onExpandedChange={setQueueOpen}
        displayText={collapseV1CapabilityContextForDraft}
        edit={(q) => {
          setEditing(q.inputId);
          setEditingDraft(collapseV1CapabilityContextForDraft(q.text));
        }}
      />
    ) : null;

  const activeDraft = editing !== null ? editingDraft : draft;
  const canSend = (editing !== null ? editingDraft.trim() !== "" : (composer.hasContent || uploads.attachments.length > 0) && !uploads.pending && !uploads.hasFailed && !modelDock.holdsDraft) && !fenced;
  const macPlatform = typeof navigator !== "undefined" && /mac|iphone|ipad|ipod/i.test(navigator.platform);
  const sendLabels = followUpSendButtonLabels({
    editing: editing !== null,
    running,
    card: bot.card,
    followUpBehavior,
    macPlatform,
  });
  const canDropThreadContext = editing === null && dock.active !== "question" && !dock.inputDisabled;
  const handleDropThreadContext = (refs: ReadonlyArray<V1DroppedThreadContextRef>) => {
    const cards = client.getSnapshot().state.cards;
    const chips = refs
      .filter((ref) => {
        const id = ref.threadId.trim();
        const host = ref.environmentId?.trim();
        const isRemote = Boolean(host && host !== "goat2-local");
        return id.length > 0 && (isRemote || id !== bot.threadId);
      })
      .map((ref) => {
        const host = ref.environmentId?.trim();
        const remoteHost = host && host !== "goat2-local" ? host : undefined;
        const targetCard = remoteHost ? cards[threadKey(ref.threadId, { nodeId: remoteHost })] : cards[ref.threadId];
        const title = ref.title?.trim() || targetCard?.title || ref.threadId;
        const machine = remoteHost ? (targetCard?.machine ?? { nodeId: remoteHost, name: remoteHost }) : undefined;
        return createV1ThreadChipInsertion(ref.threadId, title, machine);
      });
    if (chips.length > 0) inputRef.current?.insertChips(chips);
  };
  const [stoppingHeldTurn, setStoppingHeldTurn] = useState(false);
  const heldNativeTurnId =
    bot.card && !bot.card.machine && bot.card.startHold?.reason === "unowned_turn"
      ? (bot.card.startHold.nativeTurnId ?? null)
      : null;
  const handleStopHeldTurn = async (nativeTurnId: string) => {
    if (!bot.card || bot.card.machine || !bot.threadId || stoppingHeldTurn) return;
    setStoppingHeldTurn(true);
    try {
      const r = await runCommand({ type: "stop_held_turn", threadId: bot.threadId, nativeTurnId });
      if (!r.ok) {
        setError(r.error?.message || webTForLocale("botChat.stopTurnFailed", undefined, locale));
        return;
      }
      if (r.value?.stopHeldTurnOutcome === "none") {
        setError(webTForLocale("botChat.turnLostThread", undefined, locale));
      }
    } finally {
      setStoppingHeldTurn(false);
    }
  };
  const hostRunStop =
    !fenced &&
    bot.card?.runStop &&
    ((running && activeRunId !== null && bot.card.runStop.runId === activeRunId) ||
      (bot.card.runStop.background && bot.card.runStop.unresponsiveAt !== undefined))
      ? {
          state: bot.card.runStop.unresponsiveAt !== undefined ? ("unresponsive" as const) : ("stopping" as const),
          runId: bot.card.runStop.runId,
          requestedAt: bot.card.runStop.requestedAt,
          background: bot.card.runStop.background,
          cloud: false,
          forceStopSupported: false,
        }
      : null;
  const activeRunStop =
    hostRunStop !== null
      ? stopState.runStop?.state === "unresponsive" &&
        stopState.runStop.runId === hostRunStop.runId &&
        hostRunStop.state !== "unresponsive"
        ? { ...hostRunStop, state: "unresponsive" as const }
        : hostRunStop
      : stopState.runStop;
  const effectiveStopButton = {
    isStopping:
      activeRunStop?.state === "unresponsive"
        ? false
        : stopState.isStopping || hostRunStop?.state === "stopping",
    requestStop:
      hostRunStop?.state === "unresponsive" && bot.threadId
        ? () => {
            if (!bot.threadId) return;
            void runCommand({ type: "stop_thread", threadId: bot.threadId, ...(bot.card?.machine ? { machine: bot.card.machine } : {}) });
          }
        : stopState.requestStop,
  };
  const hasRunningDraft = composer.hasContent || editing !== null || uploads.attachments.length > 0;
  const stopRequested = effectiveStopButton.isStopping || activeRunStop !== null;
  const showStop = Boolean(running && bot.threadId && (!hasRunningDraft || stopRequested));
  const stopAndSend = (
    <ComposerPrimaryActionButton
      mode={showStop ? "stop" : "send"}
      canSend={canSend}
      sendAriaLabel={sendLabels.ariaLabel}
      sendTitle={sendLabels.title}
      onSend={(opts) => void send(opts)}
      stop={effectiveStopButton}
      stopDataAttrs={{ "data-bot-stop": "" }}
    />
  );

  return (
    <P.ChatColumn
      transcript={transcript}
      composer={<div style={{ alignItems: "center", backgroundColor: "var(--goat2-canvas, #FFFFFF)", color: "var(--goat2-ink, #0D0D0D)", containerType: "inline-size", display: "flex", flexDirection: "column", minWidth: 0, width: "100%" }}>
        <StatusBanners items={statusBanners} maxWidth={700} paddingInline={24} workspace={bot.card?.workspace?.worktreePath ? <WorkspaceRestoreBanner key={bot.card.id} threadId={bot.card.id} worktreePath={bot.card.workspace.worktreePath} runKey={`${thread.activeRunId ?? ""}:${bot.card.status}`} /> : null} />
        {bot.threadId && <PressureHoldBanner threadId={bot.threadId} machine={bot.card?.machine} />}
        {modelDock.element}
        <BotStallDock botId={bot.botId} lines={view?.lines} onOpenTask={onOpenTask} />
        {confirmModel && welcome.kind === "preference" && welcome.selected ? <div role="alert" style={{ display: "flex", alignItems: "center", gap: 8, padding: "8px 24px" }}>
          <span>{webTForLocale("welcome.bot.confirmModel", { model: `${welcome.selected.instanceId} · ${welcome.selected.model}` }, locale)}</span>
          <ProviderButton onClick={() => { const selected = welcome.selected; if (!selected) return; void welcome.choose(selected).then((ok) => { if (ok) { setConfirmModel(null); if (confirmModel.sendAfter && latestDraftSignature.current() === confirmModel.draftSignature) void send({ ...(confirmModel.alternateModifier ? { alternateModifier: true } : {}), confirmedPreference: true }); } }); }}>{webTForLocale("welcome.bot.useModel", undefined, locale)}</ProviderButton>
          <ProviderButton onClick={() => setConfirmModel(null)}>{webTForLocale("welcome.bot.cancel", undefined, locale)}</ProviderButton>
        </div> : null}
        {dock.error && <div role="alert" style={{ color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, padding: "0 24px 6px", maxWidth: 700, width: "100%", boxSizing: "border-box" }}>{dock.error}</div>}
        {(error || editing) && (
          <div role={error ? "alert" : undefined} style={{ color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, padding: "0 24px 6px", maxWidth: 700, width: "100%", boxSizing: "border-box" }}>
            {error ?? <>{webTForLocale("thread.editingQueued", undefined, locale)} · <span {...(btn(webTForLocale("botChat.cancelEditing", undefined, locale), () => { setEditing(null); setEditingDraft(""); }) as object)} style={{ textDecoration: "underline" }}>{webTForLocale("welcome.bot.cancel", undefined, locale)}</span></>}
          </div>
        )}
        {editing === null ? <BotReplyChip polish={polish} /> : null}
        <V1ThreadComposer
          variant="bot"
          runtimeMode={modePending?.threadId === bot.threadId ? modePending.mode : bot.card?.engine.runtimeMode}
          onRuntimeModeChange={bot.threadId && bot.card && (!bot.card.machine || client.remoteThreadCommands?.() === true) ? (mode: RuntimeModeKnown) => {
            const threadId = bot.threadId;
            if (!threadId) return;
            setModePending({ threadId, mode });
            void runCommand({ type: "change_thread", threadId, runtimeMode: mode, ...(bot.card?.machine ? { machine: bot.card.machine } : {}) }).then((result) => {
              if (!result.ok) setModePending((pending) => pending?.threadId === threadId && pending.mode === mode ? null : pending);
            });
          } : null}
          statusStrip={
            showCuaStrip ? (
              <ThreadComputerUseStrip
                emergencyStopped={computerUseState.emergencyStopped}
                emergencyReason={computerUseState.reason}
                stoppedAt={computerUseState.stoppedAt}
                cursorPhase={desktopCursor?.phase ?? null}
                cursorTargetId={desktopCursor?.targetId ?? null}
                cursorNeedsYou={desktopCursor?.needsYou === true}
                dockState={dock.cuaState}
                hasActiveDockDrawer={dock.active !== null}
                botName={bot.name}
                onStopComputerUse={(reason) => sendComputerUseControl(client, "stop", bot.card?.machine, reason)}
                onResumeComputerUse={() => sendComputerUseControl(client, "resume", bot.card?.machine)}
                onReturnToBot={handleReturnToBot}
                {...(dock.resumeComputerUsePause ? { onResumePause: dock.resumeComputerUsePause } : {})}
                {...(onOpenComputerUseSettings ? { onOpenSettings: onOpenComputerUseSettings } : {})}
                locale={locale}
              />
            ) : undefined
          }
          bannerDock={
            bot.card && botAgentThreadKey && view ? (
              <V1ThreadComposerBannerStack
                threadId={botAgentThreadKey}
                card={bot.card}
                cards={effectiveBotCards}
                lines={view.lines}
                runningItems={fenced ? BOT_NO_RUNNING : view.running}
                agents={agents.entries}
                isRunning={running}
                fenced={fenced}
                parentAwaitingUser={dock.active === "approval" || dock.active === "question" || thread.openRequests.length > 0}
                hasBlockingTopDrawer={dock.active !== null}
                composerHasContent={composer.hasContent || editing !== null || uploads.attachments.length > 0}
                runStop={activeRunStop}
                providerDriver={engineProvider?.driver ?? bot.card.engineRef?.driver ?? null}
                activeRunId={activeRunId}
                providers={providerEntries}
                {...(heldNativeTurnId !== null
                  ? {
                      stoppingHeldTurn,
                      onStopHeldTurn: () => void handleStopHeldTurn(heldNativeTurnId),
                    }
                  : {})}
                stoppingBackgroundWork={stoppingBackgroundWork}
                currentCheckoutBranch={null}
                restoringBranch={false}
                onOpenThread={onOpenTask}
                onStopBackgroundWork={handleStopBackgroundWork}
                goalControlPending={goalControlPending}
                onGoalControl={handleGoalControl}
                onRestoreBranch={BOT_NOOP_RESTORE}
                attachedAbove={queueBanner}
              />
            ) : queueBanner
          }
          drawer={dock.drawer}
          triggerMenu={<V1ComposerTriggerMenu issueSearchAvailable={triggers.issueSearchAvailable} open={triggers.open} triggerKind={triggers.trigger?.kind ?? null} items={triggers.items} highlightedIndex={triggers.highlightedIndex} isLoading={triggers.isLoading} emptyMessage={triggers.emptyMessage} errorText={triggers.errorText} onRetrySearch={triggers.onRetrySearch} onHighlightIndex={triggers.setHighlightedIndex} onSelect={triggers.selectItem} onDismiss={triggers.dismiss} />}
          stashBadge={!editing && dock.active !== "question" && composer.stashEntries.length > 0 ? <V1ComposerStashBadge count={composer.stashEntries.length} menuOpen={composer.stashMenuOpen} onToggleMenu={() => composer.setStashMenuOpen((open) => !open)} /> : null}
          stashMenu={!editing && dock.active !== "question" && composer.stashMenuOpen ? <V1ComposerStashMenu entries={composer.stashEntries} shortcutLabel={composer.stashShortcutLabel} onRestore={composer.restoreStashEntry} onDelete={composer.deleteStashEntry} onClose={() => composer.setStashMenuOpen(false)} /> : null}
          input={
            <V1ComposerEditor
              draftIdentity={`bot:${bot.botId}:${editing ?? "draft"}`}
              ref={inputRef}
              value={activeDraft}
              placeholder={dock.placeholder ?? webTForLocale("agents.detail.messageAria", { name: bot.name }, locale)}
              ariaLabel={webTForLocale("agents.detail.messageAria", { name: bot.name }, locale)}
              disabled={dock.inputDisabled}
              isRunning={running && editing === null && dock.active !== "question"}
              largePastes={editing !== null ? [] : composer.largePastes}
              {...(editing === null ? { contextRecords: composer.contextRecords, onContextRecordsChange: composer.setContextRecords, draftChips: composer.draftChips, onDraftChipsChange: composer.setDraftChips } : {})}
              onChange={editing !== null ? setEditingDraft : (text) => { dock.onInput(text); workspaceCommands.refresh(); }}
              onSubmit={(opts) => void send(opts)}
              onTriggerEvent={triggers.onTriggerEvent}
              onEditorKeyDown={triggers.onEditorKeyDown}
              onHistoryNavigate={(dir) => (editing !== null || dock.active === "question" ? false : composer.navigateHistory(dir))}
              onStash={() => (editing !== null || dock.active === "question" ? false : composer.stashCurrentDraft())}
              {...(editing === null && dock.active !== "question" ? { onPasteFiles: (files) => { if (uploads.available) uploads.add([...files]); else notifyFileAttachmentsUnavailable(); }, onPasteFolders: (folders) => addComposerFolders({ folders, editor: inputRef.current, remote: bot.card?.machine !== undefined }) } : {})}
              {...(editing === null ? { onLargePaste: composer.handleLargePaste, onRemoveLargePaste: composer.removeLargePaste, onExpandLargePaste: composer.expandLargePaste } : {})}
            />
          }
          dropTargetKey={`bot:${bot.botId}`}
          editorRef={canDropThreadContext ? inputRef : undefined} folderDropRemote={bot.card?.machine !== undefined}
          onDropThreadContext={canDropThreadContext ? handleDropThreadContext : null}
          attachments={editing === null && dock.active !== "question" ? uploads : null}
          picker={<div style={{ display: "flex", alignItems: "center", gap: 2, minWidth: 0, flexShrink: 1 }}><ContextUsageRing usage={contextUsage} fallbackMaxTokens={contextFallbackMaxTokens} modelName={contextModelName} onCompact={compaction.onCompact} compactDisabled={compaction.compactDisabled} compactBusy={compaction.compacting} compactDisabledReason={compaction.compactDisabledReason} compactError={compaction.compactError} /><BotModelPicker welcome={welcome} bot={bot} running={running || (!fenced && bot.card?.status === "running")} openRequestNonce={modelPickerNonce} /></div>}
          voice={{ scopeKey: bot.threadId ?? `bot:${bot.botId}`, disabled: dock.inputDisabled || editing !== null, onTranscript: (text) => inputRef.current?.insertTextAtCursor(text) }}
          send={dock.primary ?? stopAndSend}
        />
      </div>}
    />
  );
}

function TextButton({ label, onClick }: { label: string; onClick: () => void }) {
  return <span {...(btn(label, onClick) as object)} style={{ color: "var(--goat2-ink, #0D0D0D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, lineHeight: "16px", textDecoration: "underline", textUnderlineOffset: 2 }}>{label}</span>;
}

function UserBubble({ text }: { text: string }) {
  return <P.SentMessage text={text} face={null} status={null} actions={null} />;
}

// ---------------------------------------------------------------- right panel

/** The face gallery's faces (board 2D0-1): v1's face engine in a given state. */
function GalleryFace({ face, size, state }: { face: Parameters<RenderFace>[0]; size: number; state: Parameters<RenderFace>[2] }) {
  return <V1BotFaceAt shape={face.shape} color={face.color} main={face.main} size={size} place="list" state={state} />;
}
