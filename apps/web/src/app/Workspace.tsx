import { useLatestRef, useStableCallback } from "../lib/useLatest.ts";
// The GOAT 2 workspace: rail, sidebar, top bar, the screen for the open mode, the command palette and the auth gates.
import { openPaletteProject, startWorkspaceFocus, openArtifactInThreadPanel, useThreadRightPanel, V1ThreadRightPanel, appendArtifactRevisionDraft, closeShortcutsHelp, isDefaultKeybindingCommand, isGoat2RailCustomized, KeyboardShortcutsDialog, openCommandPalette, ProviderUpdatesSidebarAction, RailAccountMenu, RailHostPressureWarning, RailMorePopover, resolveGoat2RailDestinations, resolveHostThreadSearcher, setV1Location, setV1Navigator, SidebarResizeHandle, toggleShortcutsHelp, toggleThreadRightPanel, useForgeCapability, usePublishHostProjects, useRailJumpShortcutLabels, useShortcutsHelpOpen, useSidebarActivityShortcutLabel, useSidebarActivityToggle, useThreadSidebarWidth, useV1InboxSummary, V1Boundary, V1CommandPalette, type RailMoreDestinationEntry } from "../surfaces.shell.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { openThreadPatch } from "../notifications/openThreadPatch.ts";
import { Suspense, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { mergeProps } from "@base-ui/react/merge-props";
import { useShallow } from "zustand/react/shallow";
import * as P from "../paper/parts.tsx";
import { Rail as PaperRail } from "../paper/parts.tsx"; // By name: a compiled `P.Rail` held P in a local, keeping every part in the entry.
import { useArtifactsFeed } from "../artifacts/api.ts";
import { ARTIFACTS_PAGE_PANEL_ID, artifactPanelTab, onOpenArtifactSourceThread, onOpenArtifactsStudio, onOpenInArtifacts, onRequestArtifactRevision } from "../artifacts/navigation.ts";
import { useClient, useHostContext, useHostSelector, useMachineInterest } from "../host/HostProvider.tsx";
import { useHostProjects } from "../host/useHostProjects.ts";
import { botRows, type BotRowData } from "../host/store.ts";
import { useBotChatSelection } from "../bot-home/BotChatTabs.tsx";
import { rememberBotChat } from "../bot-home/botChatTabs.ts";
import { botNavigationIds, stepBotId } from "../ui-state/botNavigation.ts";
import { addToRail, moveRailItem, removeFromRail, resetRailPrefs, setRailItemShown, useUi, type UiState, type UiStore } from "../ui-state/uiState.ts";
import { useResponsiveSidebar } from "../ui-state/useNarrowViewport.ts";
import { NARROW_DESKTOP_QUERY } from "@goat2/client";
import { bindUiHistory } from "../ui-state/history.ts";
import { dispatchDailyShortcut, dispatchForwardedCommand, liveDailyShortcutLookup } from "../ui-state/v1ShortcutsDispatch.ts";
import { mayMatchDailyShortcutEvent, modShortcutLabel } from "../ui-state/shortcuts.ts";
import { resolveV1Navigation } from "../ui-state/v1Navigation.ts";
import { subscribeBotPanelFileOpens } from "../bot-home/botPanelFileOpens.ts";
import { installRightPanelHost } from "../rightPanel/panelHost.ts";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { LazyAgentsPanel } from "../threads/thread-mode/agentsPanelLazy.tsx";
import { Face } from "../bot-home/Face.tsx";
import { BOT_HOME_MACHINES_SETTINGS_PATH } from "../bot-home/BotOverviewComputers.tsx";
import { BotSidebar } from "../bot-home/BotSidebar.tsx";
import { botThreadKey } from "../host/cardSelectors.ts";
import { poolMainRows, usePoolMain, usePoolSelection } from "../bot-home/poolMainBot.ts";
import { HostConnectHub } from "../bot-home/ConnectHub.tsx";
import type { InspectorTab, InspectorView } from "../feature-sdk/slots.ts";
import { FeatureSlot } from "../feature-slots/FeatureSlot.tsx";
import { DeferredMount } from "../bot-home/deferredMount.tsx";
import { BotPanelSkeleton } from "../bot-home/BotTranscriptSkeleton.tsx";
import { BOT_CHAT_MIN_WIDTH, BOT_PANEL_SHEET_SELECTOR, botPanelSheetQuery } from "../bot-home/botPanelLayout.ts";
import { useNeedsYouCount } from "../requests/inboxCountFeed.ts";
import { BotTopActions } from "../shell/BotTopActions.tsx";
import { paneChordLabel, SPLIT_PICKER_KEYS } from "../split/paneChords.ts";
import { RAIL_WIDTH, TopBar, TopBarTitle, useTitlebarLeftLayout } from "../shell/TopBar.tsx";
import { SortableWorkspaceRail } from "../shell/SortableWorkspaceRail.tsx";
import { ACCOUNT_RAIL_ICON, RAIL_REORDER_KEYS, botRailIcon, MAIN_RAIL_ICON, MORE_RAIL_ICON, moveWorkspaceRailIcon, THREADS_RAIL_ICON, workspaceRailOrder } from "../ui-state/workspaceRailOrder.ts";
import { RailThreadsButton } from "../shell/RailThreadsButton.tsx";
import { PrivacyMaskIndicator } from "../privacy/PrivacyMaskIndicator.tsx";
import { RailDestinationTooltip } from "../shell/RailDestinationTooltip.tsx";
import { SplitThreadLayout } from "../bot-home/SplitThreadLayout.tsx";
import { LiveVoiceWorkspaceShell } from "../voice/LiveVoiceWorkspaceShell.tsx";
import { BotPanelDock } from "../bot-home/BotPanelDock.tsx";
import { restoreSplitFocus } from "../bot-home/splitFocus.ts";
import { providersSearch, setProvidersOpener } from "../providers/navigation.ts";
import { ConfirmUpdateWorkspace } from "../desktop/ConfirmUpdateWorkspace.tsx";
import { UpdateRecoveryBanner } from "../desktop/RestartCoordinators.tsx";
import { t as webTForLocale, useWebLocale, useWebT } from "../i18n/index.ts";
import { SETTINGS_ABOUT_PATH, SETTINGS_CHANNELS_PATH, SETTINGS_COMPUTER_USE_PATH, SETTINGS_GENERAL_PATH, SETTINGS_GOAT_BOT_PATH, SETTINGS_KEYBINDINGS_PATH, SETTINGS_MACHINES_PATH, SETTINGS_MEMORY_PATH, SETTINGS_PROJECTS_GIT_PATH, SETTINGS_PROVIDERS_PATH, SETTINGS_SECRETS_PATH, withPreservedScope } from "../settings/SettingsMode.tsx";
import { onOpenMediaStudio } from "../media-gen/studio.ts";
import { useMemoryDreamReview } from "../settings/memory/useMemoryDreamReview.ts";
import { routineBotOptions } from "../settings/routines/botOptions.ts";
import { RouteSuspenseFallback } from "../components/RouteSuspenseFallback.tsx";
import { hasChunkReloadGuard, LazyRouteBoundary, LazyRouteLoaded, workspaceRecoveryRoute } from "../components/LazyRouteBoundary.tsx";
import { RootErrorBoundary } from "../components/RootErrorBoundary.tsx";
import { DevImportOfferBanner } from "../onboarding/DevImportOfferBanner.tsx";
import { FirstRunIdentityGate } from "../onboarding/FirstRunIdentityGate.tsx";
import { DeferredCloudAuthGate } from "../auth/deferredCloudAuthGate.tsx";
import { shouldShowCloudAuthGate } from "../auth/shouldShowCloudAuthGate.ts";
import { useCloudAccountStore, type CloudAccountStoreSnapshot } from "../auth/cloudAccountClient.ts";
import { startHostedProviderSignIn, useHostedAuthStore } from "../hosted/hostedAuth.ts";
import { isHostedBrowserOrigin, resolveRuntimeSurfaceProfile, useHostedWorkspaceStore } from "../hosted/hostedRuntime.ts";

const FAKE_TEMP_SESSION_NOW_MS = Date.now();
const FAKE_TEMP_SESSION_EXPIRES_AT_MS = FAKE_TEMP_SESSION_NOW_MS + 2 * 60 * 60 * 1000;
import { CodeJoinGate } from "../onboarding/CodeJoinGate.tsx";
import { CodeJoinDock } from "../onboarding/CodeJoinDock.tsx";
import { AccountJoinDock } from "../onboarding/AccountJoinDock.tsx";
import { MachineCheckDialog } from "../secrets/MachineCheckDialog.tsx";
import { btn, railTrigger, railCount, useRailDestinationMeta } from "./rail.tsx";
import { ProactiveDot, useProactiveAttention } from "../bot-home/proactiveAttention.tsx";
import { HostedFullScreenOverlay, HostedPrimaryHubOfflineBanner, HostedTempSessionCountdown, HostedTopBarActions, hostedAuthGateSnapshot, hostedFullScreenOverlayKind } from "./hostedGate.tsx";
import { WorkspaceCardSync, WithHostCards, botRowsEqual, Disconnected, DesktopHostDownBanner, WorkspaceStatusBannerFallback } from "./workspaceParts.tsx";
import { BotChatRoute, SplitThreadPaneRoute, TerminalsRoute, ThreadModeRoute, WorkerPanelRoute } from "./workspaceRoutes.tsx";
import { useModeOverlays } from "./modeOverlays.ts";
import { HelpDocsDialog, ReportProblemDialog } from "../help/deferredHelpDialogs.ts";
import { openHelpDocs, openReportProblem, useHelpDialogsState } from "../help/helpDialogsStore.ts";
import { usePerceivedPerfPrewarmList } from "../hooks/usePerceivedPerfPrewarm.ts";
import { useTaskRowMenu } from "./useTaskRowMenu.ts";
import {
  ArtifactsMode,
  FleetMode,
  InboxMode,
  NewBotDialog,
  PullsMode,
  RoutinesMode,
  SettingsRouteContent,
  SplitThreadDialog,
  UsageMode,
  prewarmBotSidebarTarget,
  prewarmRailDestination,
  type WorkspaceRailPrewarmId,
} from "./workspacePrewarm.ts";

const withPrewarm = (trigger: P.El, extra: unknown, more?: P.El): P.El =>
  mergeProps<"div">(trigger, extra as P.El, more) as P.El;
// Feature slots (P15-10): the bot inspector and Media Studio are features (src/slot-features/), each its own chunk.
const BOT_PANEL_SLOT = { panel: "bot" };
const MEDIA_STAGE_SLOT = { mode: "media" };

export function Workspace({ ui: store, scene }: { ui: UiStore; scene: string | null }) {
  const dreamReview = useMemoryDreamReview();
  const locale = useWebLocale();
  const webT = useWebT();
  const [ui, setUi] = useUi(store);
  // ratchet-allow react-effect-hooks -- Artifact links and the shelf share one navigation destination.
  useEffect(() => {
    const open = () => setUi({ mode: "artifacts" });
    const stopLink = onOpenInArtifacts((artifact) => {
      openArtifactInThreadPanel(ARTIFACTS_PAGE_PANEL_ID, artifactPanelTab(artifact));
      open();
    });
    const stopShelf = onOpenArtifactsStudio(open);
    return () => { stopLink(); stopShelf(); };
  }, [setUi]);
  // ratchet-allow react-effect-hooks -- Route source-thread requests to the owning machine.
  useEffect(() => onOpenArtifactSourceThread((id, machine) => setUi({ mode: "threads", threadId: id && machine ? threadKey(id, machine) : id })), [setUi]);
  // ratchet-allow react-effect-hooks -- Apply a revision request to the composer before navigating to its thread.
  useEffect(() => onRequestArtifactRevision((id, machine, prompt) => { appendArtifactRevisionDraft(id, prompt); setUi({ mode: "threads", threadId: id && machine ? threadKey(id, machine) : id }); }), [setUi]);
  // Media Studio: "Open in Studio" / Edit / Reuse from a chat card or the right panel switches to the Media page.
  // oxlint-disable-next-line goat/react-effect-budget -- Subscribes to the module-level open-in-Media-Studio requests for the app's lifetime.
  useEffect(() => onOpenMediaStudio(() => setUi({ mode: "media" })), [setUi]);
  // Back / forward (v1 HistoryNavigationButtons) walk the places the person went (ui-state/history.ts).
  useEffect(() => bindUiHistory(store), [store]);
  // v1 decision inbox summary (gap G6): the rail's Inbox count is the requests waiting on the person.
  const inbox = useV1InboxSummary();
  // PERF-P0-05: the workspace subscribes to what it draws from the cards (bot rows, the needs-you count), never to the
  // cards map itself, so a running thread's card change re-renders the screens that show cards, not the whole app.
  // Card-driven effects (read baselines, remote read marks, desktop bridges) run in WorkspaceCardSync below.
  const hostBots = useHostSelector((s) => s.state.bots, Object.is);
  const connection = useHostSelector((s) => s.connection, Object.is);
  const demo = useHostSelector((s) => s.demo, Object.is);
  const client = useClient();
  // A task row's menu in the bot inspector (#5893): Open peeks it, Archive and Delete clear it.
  const openTaskMenu = useTaskRowMenu(client, (id) => setUi({ panelThreadId: id }), (id) => setUi((s) => (s.panelThreadId === id ? { panelThreadId: null } : {})));
  const poolMain = usePoolMain(client);
  useMachineInterest(poolMain && poolMain !== "waiting" && !poolMain.local ? poolMain.machine : null, "visible");
  const rows = useHostSelector((s) => poolMain === null ? botRows(s.state) : poolMainRows(s.state.cards, poolMain), botRowsEqual);
  const { desktop, build, now } = useHostContext();
  const { projects, unavailable: projectsUnavailable } = useHostProjects();
  // Publish host projects at app root so lifted CommandPalette sees them across all modes (bots, threads, fleet, inbox, settings).
  usePublishHostProjects(projects, projectsUnavailable);
  const hostSearcher = resolveHostThreadSearcher(client);
  const [settingsHash, setSettingsHash] = useState("");
  const navigationStateRef = useLatestRef({ rows: rows.map((row) => ({ botId: row.botId, threadId: botThreadKey(row) })), projects });
  useEffect(() => {
    // The model picker's sign-in button and "+" (providers/navigation.ts), on the machine they name.
    setProvidersOpener((target) =>
      setUi((s) => ({
        mode: "settings",
        settingsPath: SETTINGS_PROVIDERS_PATH,
        settingsSearch: providersSearch(s.settingsSearch, target),
      })),
    );
    // Where lifted v1 code navigates (v1 useNavigate / Link): settings paths open Settings (bare /settings -> General,
    // /settings/connections -> Machines), /projects/<key> opens Projects settings, /fleet opens Fleet, /decisions opens
    // Inbox, and "/<environmentId>/<threadId>" opens the thread (or its bot if it is a bot's home thread).
    setV1Navigator((to) => {
      // Target cleanup can run in a child ref before the v1 location catches up to this render.
      // A hash-only navigation must not route using that potentially stale location.
      const cur = navigationStateRef.current;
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
    return () => setProvidersOpener(null);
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
  const { main, selectedBot } = usePoolSelection(rows, ui.botId, poolMain, setUi, useHostSelector((s) => poolMain !== null || s.state.cardsCaughtUp, Object.is));
  const { bot, tabs: chatTabs, pending: pendingChat } = useBotChatSelection(selectedBot, hostBots);
  const needsCount = rows.filter((r) => railCount(r) > 0).length;
  const [railSearch, setRailSearch] = useState(false);
  const railMoreRef = useRef<HTMLDivElement>(null);
  const [newBot, setNewBot] = useState(scene === "2PU-1" || hasChunkReloadGuard("new-bot"));
  const [splitDialog, setSplitDialog] = useState(false);
  const splitOriginMessage = useRef<string | null>(null);
  const [botDiffThreadId, setBotDiffThreadId] = useState<string | null>(null);
  // The row the bot chat shares with its right panel: the thread panel (a document, an artifact) sizes itself against
  // it, as the thread view's panel does against its workspace row (owner 2026-12-12: it was stuck at its minimum).
  const [botPanelRow, setBotPanelRow] = useState<HTMLDivElement | null>(null);
  const [botWorkFocusNonce, setBotWorkFocusNonce] = useState(0);
  // Open Work's scroll to Tasks, kept for the bot it was asked for until that bot's inspector has mounted and shown it.
  const [workFocusRequest, setWorkFocusRequest] = useState<{ readonly botId: string; readonly nonce: number } | null>(null);
  const clearWorkFocusRequest = useStableCallback(() => setWorkFocusRequest(null));
  // Leaving that bot first cancels it: coming back later never jumps to Tasks on its own.
  if (workFocusRequest !== null && workFocusRequest.botId !== bot?.botId) setWorkFocusRequest(null);
  // The bot thread's own right panel (Files, a file, Changes): keyed by machine for a bot on another machine, as the
  // timeline's file links and turn diffs write to it.
  const botPanelThreadId = bot ? botThreadKey(bot) : null;
  const botDiffPanel = useThreadRightPanel(botPanelThreadId);
  const openPalette = () => openCommandPalette();

  const toggleDesktopSidebar = () => setUi((s) => ({ sidebarOpen: !s.sidebarOpen }));
  // MUX-4: below 880px the sidebar overlays the well (Cmd+B toggles it) and the desktop preference stays as it was.
  const responsiveSidebar = useResponsiveSidebar(ui.sidebarOpen, toggleDesktopSidebar, undefined, { query: NARROW_DESKTOP_QUERY });
  const toggleSidebar = responsiveSidebar.toggle;
  const globalNeedsYouCount = useNeedsYouCount();
  const titlebarLayout = useTitlebarLeftLayout();
  const stageLayout = { railWidth: RAIL_WIDTH, titlebarInsetLeft: titlebarLayout.insetLeft };
  const sharedSidebarWidth = useThreadSidebarWidth({
    insetLeft: titlebarLayout.insetLeft,
    railWidth: RAIL_WIDTH,
    bellCount: globalNeedsYouCount,
  });
  const modeHasSidebar = ui.mode !== "fleet";
  const toggleDesktopRightPanel = () => { setBotDiffThreadId(null); setUi((s) => ({ panelOpen: !s.panelOpen })); };
  // UX audit R13: the bot's right panel is a sheet below 1024 px, or wherever docking it would leave the chat under 480 px.
  const botPanelQuery = botPanelSheetQuery(responsiveSidebar.inlineOpen && modeHasSidebar ? sharedSidebarWidth.width : 0);
  const responsiveRightPanel = useResponsiveSidebar(ui.panelOpen, toggleDesktopRightPanel, () => setUi({ panelOpen: true }), { query: botPanelQuery, sheetSelector: BOT_PANEL_SHEET_SELECTOR });
  const toggleBotRightPanel = responsiveRightPanel.toggle;
  const closeRightPanelOverlay = responsiveRightPanel.closeOverlay;
  // Shows the bot thread's own right panel in place of the inspector (its Back control returns to the inspector).
  const showBotThreadPanel = useStableCallback(() => {
    if (!bot?.threadId) return;
    setBotDiffThreadId(bot.threadId);
    setUi({ splitThreadId: null, panelThreadId: null, panelOpen: true });
    responsiveRightPanel.openOverlay();
  });
  // A file or folder link in the bot's chat opens that thread's Files surface (ChatMarkdown -> rightPanelStore.openFile);
  // the bot layout shows it, as the thread view's own panel does.
  // oxlint-disable-next-line goat/react-effect-budget -- Subscribes to the right-panel store for the shown bot thread's file opens.
  useEffect(
    () => (botPanelThreadId === null ? undefined : subscribeBotPanelFileOpens(botPanelThreadId, showBotThreadPanel)),
    [botPanelThreadId, showBotThreadPanel],
  );
  // The panel a clicked link opens in (rightPanel/openPanelTab.ts): the thread's, the bot's or the Artifacts page's. A
  // worker's panel and the thread beside a Bot Chat are other threads, so their links open outside this window.
  const panelRefHere = useStableCallback(() =>
    ui.mode === "threads" ? rightPanelThreadRef(ui.threadId)
      : ui.mode === "bots" ? (bot?.threadId && botPanelThreadId !== null ? rightPanelThreadRef(botPanelThreadId) : null)
      : ui.mode === "artifacts" ? rightPanelThreadRef(ARTIFACTS_PAGE_PANEL_ID)
      : null);
  const revealPanelHere = useStableCallback(() => {
    if (ui.mode === "bots") showBotThreadPanel();
  });
  const openThreadWithPanel = useStableCallback((ref: ReturnType<typeof rightPanelThreadRef>) => {
    const owner = rows.find((row) => row.threadId && botThreadKey(row) === ref.threadId);
    if (!owner?.threadId) {
      setUi({ mode: "threads", threadId: ref.threadId, nativeAgent: null });
      return;
    }
    setBotDiffThreadId(owner.threadId);
    setUi({ mode: "bots", botId: owner.botId, splitThreadId: null, panelThreadId: null, panelOpen: true });
    responsiveRightPanel.openOverlay();
  });
  // ratchet-allow react-effect-hooks -- installs this window's right panel host, before a queued deep link asks for it
  useLayoutEffect(
    () => installRightPanelHost({ panelRef: panelRefHere, reveal: revealPanelHere, openThread: openThreadWithPanel }),
    [panelRefHere, revealPanelHere, openThreadWithPanel],
  );
  const splitThreadId = ui.splitThreadId;
  // Switching the thread of an open split keeps the message the split was first opened from: Close returns there.
  const openSplitDialog = useStableCallback(() => {
    if (!splitThreadId) splitOriginMessage.current = document.activeElement?.closest<HTMLElement>("[data-message-id]")?.dataset.messageId ?? null;
    setSplitDialog(true);
  });
  useModeOverlays({ botsMode: ui.mode === "bots", modeHasSidebar, splitThreadId, panelOpen: ui.panelOpen, rightPanel: responsiveRightPanel, sidebar: responsiveSidebar });
  const sidebarActivity = useSidebarActivityToggle();
  const sidebarActivityShortcutLabel = useSidebarActivityShortcutLabel();
  const sidebarActivityRef = useLatestRef(sidebarActivity);
  const expandedWithSidebar = responsiveSidebar.inlineOpen && modeHasSidebar;
  // Shortcuts and the palette read the cards when they fire, from the store (the workspace holds no cards).
  const shortcutState = () => ({
    ui,
    rows,
    main,
    bot,
    cards: client.getSnapshot().state.cards,
    projects,
    rightPanelOpen: responsiveRightPanel.effectiveOpen,
    rightPanelOverlayOpen: responsiveRightPanel.overlayOpen,
  });
  const shortcutStateRef = useLatestRef(shortcutState);
  const openSplitThread = useStableCallback(() => {
    if (!shortcutStateRef.current().bot) return false;
    openSplitDialog();
    return true;
  });
  useEffect(() => {
    const stopFocus = startWorkspaceFocus();
    const deps = () => ({
      state: shortcutStateRef.current(),
      client,
      setUi,
      toggleSidebar: () => {
        const mode = shortcutStateRef.current().ui.mode;
        if (mode !== "fleet") toggleSidebar();
      },
      toggleSidebarActivity: () => {
        void sidebarActivityRef.current.toggleActivity();
      },
      toggleBotRightPanel,
      closeRightPanelOverlay,
      openSplitThread,
      toggleShortcutsHelp,
      closeShortcutsHelp,
    });
    const onKey = (e: KeyboardEvent) => {
      // Plain typing skips the state snapshot (and the DOM reads inside dispatchDailyShortcut) entirely.
      if (!mayMatchDailyShortcutEvent(e, liveDailyShortcutLookup)) return;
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

  // Only macOS Electron (`hiddenInset`) reserves top-left space for native traffic lights; Windows/Linux
  // Desktop use top-right titleBarOverlay and Web omits the generated Paper `P.TrafficLights` mockup.
  const lights = titlebarLayout.hasMacTrafficLights ? <div data-no-drag="" style={{ width: 52, height: 12, flexShrink: 0 }} /> : null;
  const openGoatHome = () => setUi({ mode: "bots", botId: "main", panelThreadId: null });
  const toggleSidebarActivity = () => {
    if (shortcutStateRef.current().ui.mode !== "threads") return;
    void sidebarActivity.toggleActivity();
  };
  const toggleModeSidebar = () => {
    if (modeHasSidebar) toggleSidebar();
  };
  const stamp = build ? (
    <HintTooltip label={webT("app.buildStampTitle", { branch: build.branch, builtAt: build.builtAt })} describe>
      <span data-build-stamp="" style={{ color: "var(--goat2-faint, #8F8F8F)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, lineHeight: "16px", marginRight: 8, whiteSpace: "nowrap" }}>
        {build.commit.slice(0, 7)}{build.dirty ? "+" : ""} · {build.branch}
      </span>
    </HintTooltip>
  ) : demo ? (
    <HintTooltip label={webT("app.demoTooltip")} describe><span data-demo-tag="" style={{ color: "var(--goat2-faint, #8F8F8F)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, lineHeight: "16px", marginRight: 8, padding: "0 6px", borderRadius: 4, background: "var(--goat2-surface-muted, #F3F3F3)" }}>{import.meta.env.VITE_GOAT2_COMMIT ? webT("app.demoCommit", { commit: import.meta.env.VITE_GOAT2_COMMIT }) : webT("app.demo")}</span></HintTooltip>
  ) : null;
  // The workspace reads only the hosted gate fields; host lists, paths and lite threads re-render the hosted parts that show them.
  const hostedSnap = useHostedWorkspaceStore(useShallow((snapshot) => ({ active: snapshot.active, gate: snapshot.gate, mobileView: snapshot.mobileView })));
  const renderTopBar = (title: ReactNode, actions: ReactNode = stamp, showBell = false) => {
    const mergedActions = hostedSnap.active ? <HostedTopBarActions actions={actions} /> : actions;
    return (
      <TopBar
        lights={lights}
        controlsLeft={titlebarLayout.controlsLeft}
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
  const splitTitle = useHostSelector((s) => (splitThreadId ? s.state.cards[splitThreadId]?.title ?? null : null), Object.is);
  const botTopBar = renderTopBar(
    bot ? <P.TopTitle face={<Face bot={bot} size={20} live />} name={bot.name} button={{}} /> : null,
    <BotTopActions stamp={stamp} splitLabel={webT("split.open")} splitShortcut={paneChordLabel(SPLIT_PICKER_KEYS, navigator.platform)} onSplit={openSplitDialog}
      panelLabel={webT("nav.toggleRightPanel")} panelShortcut={isDefaultKeybindingCommand("rightPanel.toggle") ? modShortcutLabel("\\") : null}
      panelOpen={responsiveRightPanel.effectiveOpen} onTogglePanel={toggleBotRightPanel} />,
  );

  const forgeEnabled = useForgeCapability(client);
  const artifactsFeed = useArtifactsFeed(client);
  // Unknown until host_status answers: kept off the rail so it never flashes in on a host without artifacts.
  const artifactsAvailable = artifactsFeed.known && artifactsFeed.available;
  const railPrewarm = usePerceivedPerfPrewarmList<WorkspaceRailPrewarmId>("rail-destination", prewarmRailDestination);
  const proactiveAttention = useProactiveAttention(ui.mode === "bots" && !pendingChat && bot?.role === "main" && !bot.card?.machine);
  const railDestinationMeta = useRailDestinationMeta({ artifactsAvailable, inbox, locale, setUi, ui });
  const explicitlyHiddenScheduled = ui.railPrefs?.hidden?.includes("scheduled") ?? false;
  const resolvedRailDestinations = resolveGoat2RailDestinations(ui.railPrefs, { pullRequestsSupported: forgeEnabled, artifactsAvailable }).map((item) =>
    item.id === "scheduled" && !explicitlyHiddenScheduled ? { ...item, shown: true } : item,
  );
  const railOrder = workspaceRailOrder(ui.railBots, ui.railPrefs?.order);
  const defaultOrder = workspaceRailOrder(ui.railBots);
  const knownIcons = new Set(defaultOrder);
  const orderCustomized = railOrder.filter((id) => knownIcons.has(id)).some((id, index) => id !== defaultOrder[index]);
  const railCustomized = railOrder.includes(ACCOUNT_RAIL_ICON) || orderCustomized || explicitlyHiddenScheduled || isGoat2RailCustomized(ui.railPrefs, { pullRequestsSupported: forgeEnabled, artifactsAvailable });

  const railMoreDestinations: RailMoreDestinationEntry[] = resolvedRailDestinations.map((entry) => {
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
  });

  // Cmd+Option+1..9 (Ctrl+Alt+1..9 off macOS) opens the rail's destinations top to bottom in visual railOrder
  // (More and the account menu have no slot). Cmd+1..9 stays with the inner sidebar.
  const railJumpLabels = useRailJumpShortcutLabels();
  const railExtraRows = ui.railBots.map((id) => rows.find((r) => r.botId === id)).filter((r): r is BotRowData => !!r && r.role !== "main");
  const shownRailDestinations = resolvedRailDestinations.filter((item) => item.shown);
  const jumpableIds = new Set<string>([
    ...(main ? [MAIN_RAIL_ICON] : []),
    ...railExtraRows.map((r) => botRailIcon(r.botId)),
    THREADS_RAIL_ICON,
    ...shownRailDestinations.map((item) => item.id),
  ]);
  const railSlotIndex = new Map<string, number>();
  for (const id of railOrder) {
    if (jumpableIds.has(id)) railSlotIndex.set(id, railSlotIndex.size);
  }
  const railSlot = (id: string, name: string) => {
    const index = railSlotIndex.get(id) ?? 0;
    return { index, name, shortcut: railJumpLabels[index] ?? null };
  };
  const mainProactive = proactiveAttention && !main?.card?.machine;
  const railIcons = new Map<string, ReactNode>();
  if (main) {
    railIcons.set(
      MAIN_RAIL_ICON,
      <RailDestinationTooltip label={main.name} slot={railSlot(MAIN_RAIL_ICON, main.name)}>{(trigger) => <P.RailMainBot face={<Face bot={main} size={17} place="rail" />} badge={needsCount > 0 ? <P.RailBadge count={needsCount} /> : mainProactive ? <span style={{ position: "absolute", right: 1, top: 1 }}><ProactiveDot /></span> : null}
        button={railTrigger(btn(mainProactive ? main.name + ", " + webT("botSidebar.proactiveUnread") : main.name, () => setUi({ mode: "bots", botId: main.botId, panelThreadId: null }), { "data-active": ui.mode === "bots" && ui.botId === main.botId }), withPrewarm(trigger, railPrewarm.propsFor("bots", ui.mode !== "bots")))} />}</RailDestinationTooltip>,
    );
  }
  for (const r of railExtraRows) {
    const iconId = botRailIcon(r.botId);
    railIcons.set(
      iconId,
      <RailDestinationTooltip label={r.name} slot={railSlot(iconId, r.name)}>{(trigger) => <P.RailMainBot face={<Face bot={r} size={17} place="rail" />} badge={railCount(r) > 0 ? <P.RailBadge count={railCount(r)} /> : null}
        button={railTrigger(btn(r.name, () => setUi({ mode: "bots", botId: r.botId, panelThreadId: null }), { "data-active": ui.mode === "bots" && ui.botId === r.botId }), trigger)} />}</RailDestinationTooltip>,
    );
  }
  railIcons.set(
    THREADS_RAIL_ICON,
    <RailDestinationTooltip label={webT("nav.threads")} slot={railSlot(THREADS_RAIL_ICON, webT("nav.threads"))}>{(trigger) => <RailThreadsButton active={ui.mode === "threads"} button={withPrewarm(trigger, railPrewarm.propsFor("threads", ui.mode !== "threads"), { "aria-keyshortcuts": RAIL_REORDER_KEYS, "aria-label": webT("nav.threads"), onClick: () => setUi({ mode: "threads" }) })} />}</RailDestinationTooltip>,
  );
  railIcons.set(
    MORE_RAIL_ICON,
    <div ref={railMoreRef} style={{ position: "relative" }}>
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
    </div>,
  );
  const railTopCount = railIcons.size;
  for (const item of shownRailDestinations) {
    railIcons.set(
      item.id,
      <div data-rail-dest={item.id}>
        <RailDestinationTooltip label={railDestinationMeta[item.id].tooltip ?? railDestinationMeta[item.id].label} slot={railSlot(item.id, railDestinationMeta[item.id].label)}>{(trigger) => railDestinationMeta[item.id].renderRailItem(withPrewarm(trigger, railPrewarm.propsFor(item.id)))}</RailDestinationTooltip>
      </div>,
    );
  }
  railIcons.set(
    ACCOUNT_RAIL_ICON,
    <RailAccountMenu
      active={ui.mode === "settings"}
      build={build ? `${build.commit.slice(0, 7)}${build.dirty ? "+" : ""} · ${build.branch}` : demo ? "Demo" : null}
      settingsPath={ui.settingsPath ?? SETTINGS_GENERAL_PATH}
      onOpen={(path) => setUi((s) => ({ mode: "settings", settingsPath: path, settingsSearch: withPreservedScope(s.settingsSearch) }))}
      onOpenMachines={() => setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_MACHINES_PATH, settingsSearch: withPreservedScope(s.settingsSearch) }))}
      onOpenHelp={() => openHelpDocs()}
      onOpenReportProblem={() => openReportProblem()}
    />,
  );
  const rail = (
    <SortableWorkspaceRail icons={railIcons} order={railOrder} topCount={railTopCount} navContainerRef={railPrewarm.containerProps.ref}
      onMove={(from, to) => setUi((state) => moveWorkspaceRailIcon(state, from, to))}
      bottom={
        <>
          <PrivacyMaskIndicator onOpenSetting={() => { setSettingsHash("#privacy-mask"); setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_GENERAL_PATH, settingsSearch: withPreservedScope(s.settingsSearch) })); }} />
          <V1Boundary><RailHostPressureWarning /></V1Boundary>
          <V1Boundary><ProviderUpdatesSidebarAction variant="sidebar" autoCheck /></V1Boundary>
        </>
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
          proactiveUnread={mainProactive}
          setUi={setUi}
          connection={connection}
          onNewBot={() => {
            setNewBot(true);
            if (responsiveSidebar.overlayOpen) responsiveSidebar.closeOverlay();
          }}
          onOpenPalette={() => openPalette()}
          onPrewarm={(target) => prewarmBotSidebarTarget(client, target)}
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
  const openSplitThreadFull = (id: string) => {
    responsiveRightPanel.closeOverlay();
    setUi({ mode: "threads", threadId: id, splitThreadId: null, panelOpen: false });
  };
  // P1-04.1 (GOAT 1 #3367): the panel stays mounted, in one place in the tree, across the docked/sheet breakpoint, so a
  // typed search or an open tab survives the window crossing it (v1 goatBotLayout.ts:212-246 keeps an open Home open).
  // Narrowing hides an open docked panel instead of covering the chat with its sheet (it is open by default here, unlike
  // v1's Home); opening it shows the sheet as left. Widening with the sheet open docks it.
  const botPanelShown = responsiveRightPanel.effectiveOpen || Boolean(ui.splitThreadId && ui.panelOpen);
  const botPanelKept = (responsiveRightPanel.isNarrow && ui.panelOpen) || responsiveRightPanel.overlayHeld;
  const [inspectorTabState, setInspectorTabState] = useState<InspectorView>({
    botId: null,
    tab: "activity",
  });
  const inspectorBot = bot ? threadKey(bot.botId, bot.card?.machine) : null; // main bots on two machines share an id
  const activeInspectorTab: InspectorTab = inspectorTabState.botId === inspectorBot ? inspectorTabState.tab : "activity";
  const botInspectorActivityVisible =
    botPanelShown &&
    !splitThreadId &&
    !ui.panelThreadId &&
    !(bot?.threadId && botDiffThreadId === bot.threadId && botDiffPanel.open) &&
    activeInspectorTab === "activity";
  const botRightPanelContent = bot && (botPanelShown || botPanelKept)
    ? (splitThreadId
        ? <WithHostCards render={(cards) => <SplitThreadPaneRoute threadId={splitThreadId} cards={cards} onOpen={openSplitThreadFull} onOpenComputerUseSettings={() => setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_COMPUTER_USE_PATH, settingsSearch: withPreservedScope(s.settingsSearch) }))} />} />
        : ui.panelThreadId
        ? <WorkerPanelRoute threadId={ui.panelThreadId} onBack={() => setUi({ panelThreadId: null })} onOpen={() => { responsiveRightPanel.closeOverlay(); setUi((s) => ({ mode: "threads", threadId: s.panelThreadId, panelThreadId: null })); }} />
        : bot.threadId && botDiffThreadId === bot.threadId && botDiffPanel.open
          ? <V1Boundary style={{ display: "flex", flexDirection: "column", height: "100%", minWidth: 0 }}>
              <V1ThreadRightPanel
                threadId={botPanelThreadId}
                cwd={effectiveThreadCwd(bot.card)}
                container={botPanelRow}
                siblingMinWidth={BOT_CHAT_MIN_WIDTH}
                ownsDesktopTitleBar={false}
                agentsSurface={(key, revision, sourceThreadId) => {
                  const threadId = sourceThreadId ?? botPanelThreadId;
                  return threadId === null ? null : <Suspense fallback={null}><LazyAgentsPanel key={threadId} threadId={threadId} client={client} selectedAgentKey={key} selectionRevision={revision}
                    onOpenThread={(id) => setUi({ splitThreadId: null, panelThreadId: id, panelOpen: true })}
                    onOpenAgent={(agent) => setUi(agent.childThreadId ? { splitThreadId: null, panelThreadId: agent.viewThreadId ?? agent.childThreadId, panelOpen: true } : { mode: "threads", threadId, nativeAgent: { parentThreadId: agent.parentThreadId, key: agent.key } })} /></Suspense>;
                }}
                back={{ label: webTForLocale("botHome.peekBack", undefined, locale), onClick: () => setBotDiffThreadId(null) }}
              />
            </V1Boundary>
          : <DeferredMount key={bot.botId} fallback={<BotPanelSkeleton />}><FeatureSlot slot="thread.sidePanel" context={BOT_PANEL_SLOT} pending={<BotPanelSkeleton />} props={{ bot, scene, hiddenSuggestions: ui.hiddenBotSuggestions ?? [],
              focusWorkNonce: botWorkFocusNonce,
              focusWorkRequest: workFocusRequest?.botId === bot.botId ? workFocusRequest.nonce : null,
              onFocusWorkHandled: clearWorkFocusRequest,
              onHideSuggestion: (id) => setUi((s) => ({ hiddenBotSuggestions: [...(s.hiddenBotSuggestions ?? []).filter((x) => x !== id), id] })),
              onOpenTask: (id) => setUi({ panelThreadId: id }),
              onTaskMenu: openTaskMenu,
              onOpenMemory: () => leaveBotFor({ mode: "settings", settingsPath: SETTINGS_MEMORY_PATH, settingsSearch: bot.card?.machine ? { scopeMachine: bot.card.machine.nodeId } : {} }),
              onEdit: () => leaveBotFor({ mode: "settings", settingsPath: SETTINGS_GOAT_BOT_PATH, settingsSearch: bot.card?.machine ? { botId: bot.botId, scopeMachine: bot.card.machine.nodeId } : { botId: bot.botId } }),
              onOpenMachines: () => leaveBotFor({ mode: "settings", settingsPath: BOT_HOME_MACHINES_SETTINGS_PATH, settingsSearch: {} }),
              onOpenRoutines: () => leaveBotFor({ mode: "routines", routineDraftBotId: bot.botId }),
              onOpenChannels: () => leaveBotFor({ mode: "settings", settingsPath: SETTINGS_CHANNELS_PATH, settingsSearch: bot.card?.machine ? { channel: "slack", scopeMachine: bot.card.machine.nodeId } : { channel: "slack" } }),
              onOpenMediaStudio: () => leaveBotFor({ mode: "media" }),
              activeTab: activeInspectorTab, activeBucket: inspectorTabState.botId === inspectorBot ? (inspectorTabState.bucket ?? null) : null, onBucketChange: (bucket) => setInspectorTabState({ botId: inspectorBot, tab: activeInspectorTab, bucket }),
              onTabChange: (nextTab) => setInspectorTabState((s) => ({ botId: inspectorBot, tab: nextTab, bucket: s.botId === inspectorBot ? (s.bucket ?? null) : null })) }} /></DeferredMount>)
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
  const mainArea = pendingChat
    ? <P.Main chat={<>{chatTabs}{pendingChat}</>} panel={null} />
    : bot
    ? <SplitThreadLayout split={Boolean(ui.splitThreadId && botRightPanelContent)} title={splitTitle} onSwitch={openSplitDialog} onOpenFull={splitThreadId && splitTitle !== null ? () => openSplitThreadFull(splitThreadId) : undefined} onClose={closeSplitPane} rowRef={setBotPanelRow} chat={<div data-bot-chat-column="" style={{ display: "flex", flexDirection: "column", flex: 1, minWidth: 0, minHeight: 0 }}>{chatTabs}<BotChatRoute key={JSON.stringify([bot.poolKey, bot.botId, botPanelThreadId])} bot={bot} rightPanelOpen={botInspectorActivityVisible} onOpenTask={(id) => { setUi({ splitThreadId: null, panelThreadId: id, panelOpen: true }); responsiveRightPanel.openOverlay(); }} onOpenWork={() => { setBotDiffThreadId(null); setInspectorTabState({ botId: inspectorBot, tab: "activity" }); setUi({ splitThreadId: null, panelThreadId: null, panelOpen: true }); responsiveRightPanel.openOverlay(); setBotWorkFocusNonce((n) => n + 1); setWorkFocusRequest((r) => ({ botId: bot.botId, nonce: (r?.nonce ?? 0) + 1 })); }} onShowTurnDiff={showBotThreadPanel} onOpenComputerUseSettings={() => setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_COMPUTER_USE_PATH, settingsSearch: bot.card?.machine ? { scopeMachine: bot.card.machine.nodeId } : withPreservedScope(s.settingsSearch) }))}
      onOpenBotSettings={() => leaveBotFor({ mode: "settings", settingsPath: SETTINGS_GOAT_BOT_PATH, settingsSearch: { botId: bot.botId, ...(bot.card?.machine ? { scopeMachine: bot.card.machine.nodeId } : {}) } })} onOpenProviderSettings={(instanceId) => leaveBotFor({ mode: "settings", settingsPath: SETTINGS_PROVIDERS_PATH, settingsSearch: { instanceId, ...(bot.card?.machine ? { scopeMachine: bot.card.machine.nodeId } : {}) } })} /></div>} panel={botRightPanel} />
    : <P.Main chat={poolMain && connection === "open" ? <div role="status">{webT("context.cannotAccept")}</div> : <Disconnected />} panel={null} />;

  const projectsUnavailableRef = useLatestRef(projectsUnavailable);
  const paletteBots = rows.map((r) => ({
    botId: r.botId,
    name: r.name,
    purpose: r.purpose,
    role: r.role,
    threadId: botThreadKey(r),
  }));
  const activePaletteThreadId = ui.mode === "threads" ? ui.threadId : null;
  const activePaletteCwd =
    useHostSelector((s) => activePaletteThreadId ? effectiveThreadCwd(s.state.cards[activePaletteThreadId]) : null, Object.is);

  const commandPalette = (
    <V1CommandPalette
      browse={async (partialPath, cwd, machine) => {
        const r = await client.command({ type: "browse_directory", partialPath, ...(cwd ? { cwd } : {}), ...(machine ? { machine } : {}) });
        return (r.ok ? r.value?.directoryBrowse : undefined) ?? { error: r.error ?? { message: webT("app.hostRefused") } };
      }}
      createDirectory={async (parentPath, name, machine) => {
        const r = await client.command({ type: "create_directory", parentPath, name, ...(machine ? { machine } : {}) });
        return (r.ok ? r.value?.directoryCreated : undefined) ?? { error: r.error ?? { message: webT("app.hostRefused") } };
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
      cards={() => shortcutStateRef.current().cards}
      openThread={(threadId) => setUi({ mode: "threads", threadId })}
      openNewThread={() => setUi({ mode: "threads", threadId: null })}
      openBot={(botId) => setUi({ mode: "bots", botId, panelThreadId: null })}
      stepBot={(direction) => {
        const cur = shortcutStateRef.current();
        const target = stepBotId(botNavigationIds(cur.rows, cur.ui.pinned), cur.ui.mode === "bots" ? cur.ui.botId : null, direction);
        if (target) setUi({ mode: "bots", botId: target, panelThreadId: null });
      }}
      projectsUnavailable={() => projectsUnavailableRef.current}
      searcher={hostSearcher}
      connected={connection === "open"}
      bots={paletteBots}
      cwd={activePaletteCwd}
      activeThreadId={activePaletteThreadId}
      isNewChatOpen={() => { const current = shortcutStateRef.current().ui; return current.mode === "threads" && current.threadId === null; }}
      onToggleRightPanel={() => {
        const current = shortcutStateRef.current().ui;
        if (current.mode === "threads") {
          toggleThreadRightPanel(current.threadId);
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
  // #5906: the disconnected screen explains a host that is down by itself; every other screen gets the banner.
  let showsDisconnected = false;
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
          const botRow = rows.find((r) => botThreadKey(r) === threadId);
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
      <ThreadModeRoute
        ui={ui}
        setUi={setUi}
        rail={rail}
        lights={null}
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
  } else if (ui.mode === "terminals") {
    // Lane T2: the dedicated Terminals workspace (no chat timeline, composer or drawer), its own chunk.
    screen = <TerminalsRoute top={renderTopBar(<TopBarTitle>{webT("nav.terminals")}</TopBarTitle>, stamp)} rail={rail} wrapSidebar={responsiveSidebar.effectiveOpen ? wrapFrameSidebar : null} setUi={setUi} />;
  } else if (ui.mode === "media") {
    const mediaTop = renderTopBar(<TopBarTitle>{webT("mediaGen.nav")}</TopBarTitle>, stamp);
    screen = (
      <LazyRouteBoundary route="media-content"><FeatureSlot slot="thread.stage" context={MEDIA_STAGE_SLOT} failure="throw" pending={<P.Frame top={mediaTop} rail={rail} sidebar={null} main={<RouteSuspenseFallback />} />}
        frame={(content) => <P.Frame top={mediaTop} rail={rail} sidebar={null} main={content} />} loaded={<LazyRouteLoaded route="media-content" />}
        props={{ top: mediaTop, rail, wrapSidebar: responsiveSidebar.effectiveOpen ? wrapFrameSidebar : null, layout: stageLayout, openSettings: (path) => setUi((s) => ({ mode: "settings", settingsPath: path, settingsSearch: withPreservedScope(s.settingsSearch) })) }} /></LazyRouteBoundary>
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
          const bot = rows.find((r) => botThreadKey(r) === threadId);
          // A bot's chat tab (#4246) opens in its bot, on that tab.
          const tabOwner = bot || poolMain ? undefined : Object.values(hostBots).find((b) => b.chatTabs?.some((t) => t.threadId === threadId));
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
    showsDisconnected = !bot && !pendingChat;
    screen = (
      <>
        <P.Frame top={botTopBar} rail={rail} sidebar={sidebar} main={mainArea} />
        {splitDialog && <WithHostCards render={(cards) => <SplitThreadDialog cards={cards} currentThreadId={bot?.threadId ?? null} onClose={() => setSplitDialog(false)} onSelect={(id) => { setSplitDialog(false); setBotDiffThreadId(null); setUi({ splitThreadId: id, panelThreadId: null, panelOpen: true }); responsiveRightPanel.openOverlay(); }} />} />}
        {newBot && <LazyRouteBoundary route="new-bot"><Suspense fallback={<RouteSuspenseFallback />}><NewBotDialog onClose={() => setNewBot(false)} onCreated={(botId, machine, threadId) => {
          setNewBot(false);
          // A peer's bot may not be on the Hub roster. Navigate by its machine-scoped session, never a bare bot id.
          if (machine) {
            setUi(threadId ? openThreadPatch(threadKey(threadId, machine), client.getSnapshot().state, poolMain)
              : { mode: "settings", settingsPath: SETTINGS_GOAT_BOT_PATH, settingsSearch: { botId, scopeMachine: machine.nodeId } });
          } else {
            setUi({ mode: "bots", botId, panelThreadId: null, pinSuggestion: botId });
          }
        }}
          initial={scene === "2PU-1" ? { name: "Reviewer", purpose: "Reviews every PR before merge and asks me when unsure.", face: { shape: "squircle", color: "goat", goat: true } } : undefined} /><LazyRouteLoaded route="new-bot" /></Suspense></LazyRouteBoundary>}
      </>
    );
  }
  const [authGateDismissedForKey, setAuthGateDismissedForKey] = useState<string | null>(null);
  const isForcedAuthGate =
    scene === "auth-gate" ||
    scene === "auth-gate-device" ||
    scene === "auth-gate-waitlist" ||
    scene === "auth-gate-mesh-pending" ||
    scene === "auth-gate-mesh-pending-qr" ||
    scene === "auth-gate-mesh-waiting" ||
    scene === "auth-gate-mesh-conflict" ||
    scene === "auth-gate-mesh-conflict-fleet";
  const isHostedQrFake = scene === "hosted-qr";
  const isHostedTempFake = scene === "hosted-temp-session";
  const isHostedLive = isHostedBrowserOrigin() && !isForcedAuthGate && !scene;
  const hostedAuthSnap = useHostedAuthStore(useShallow((snapshot) => ({ status: snapshot.status, error: snapshot.error })));
  const hostedAuthGateSnap: CloudAccountStoreSnapshot | null = hostedAuthGateSnapshot(
    isHostedLive || isHostedQrFake,
    isHostedQrFake ? { status: "unauthenticated", error: null } : hostedAuthSnap,
  );
  const hostedTempSessionExpiresAt =
    useHostedAuthStore((snapshot) =>
      snapshot.session?.mode === "temporary_web_session" && typeof snapshot.session.sessionExpiresAtMs === "number"
        ? snapshot.session.sessionExpiresAtMs
        : null) ?? (isHostedTempFake ? FAKE_TEMP_SESSION_EXPIRES_AT_MS : null);
  const hostedAuthBlocking = hostedAuthGateSnap !== null;
  const hostedTierGated = isHostedLive && hostedAuthSnap.status === "tier_gated";
  const authGateEligible = !isHostedLive && ((!client.getSnapshot().demo && !scene) || isForcedAuthGate);
  const cloudAccountSnap = useCloudAccountStore(authGateEligible);
  const authGateKey = `${cloudAccountSnap.data?.account?.accountId ?? "anon"}:${cloudAccountSnap.data?.authenticated ? "1" : "0"}:${cloudAccountSnap.data?.earlyAccess?.tier ?? ""}:${cloudAccountSnap.data?.meshJoin?.state ?? ""}`;
  const initialAccountPending = authGateEligible && cloudAccountSnap.phase === "loading" && cloudAccountSnap.data === null;
  const authGateDismissed = authGateDismissedForKey === authGateKey && (isForcedAuthGate || cloudAccountSnap.skippedLocal === true);
  const setAuthGateDismissed = (dismissed: boolean) => setAuthGateDismissedForKey(dismissed ? authGateKey : null);
  const authGateBlocking =
    hostedAuthBlocking ||
    (!authGateDismissed && authGateEligible && shouldShowCloudAuthGate(cloudAccountSnap, isForcedAuthGate));
  const [authGateMounted, setAuthGateMounted] = useState(false);
  if (authGateBlocking && !authGateMounted) setAuthGateMounted(true);
  else if ((!authGateEligible || authGateDismissed) && authGateMounted) setAuthGateMounted(false);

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
  const hostedOverlayKind = hostedFullScreenOverlayKind({ hostedTierGated, active: hostedSnap.active, gate: hostedSnap.gate, showHostedMobileHandoff, showHostedMobileLite });
  const workspaceBlocked = authGateBlocking || hostedOverlayKind !== null;
  const helpDialogs = useHelpDialogsState();
  const shortcutsHelpOpen = useShortcutsHelpOpen();
  const activeReportThreadId =
    ui.mode === "threads" ? ui.threadId : ui.mode === "bots" ? botPanelThreadId : null;
  const reportBuildStamp = build
    ? `${build.commit.slice(0, 7)}${build.dirty ? "+" : ""} · ${build.branch}`
    : demo
      ? "Demo"
      : null;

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
        {!isHostedLive && !workspaceBlocked ? (
          <V1Boundary style={{ display: "contents" }}>
            <UpdateRecoveryBanner />
          </V1Boundary>
        ) : null}
        {hostedTempSessionExpiresAt !== null ? (
          <HostedTempSessionCountdown expiresAtMs={hostedTempSessionExpiresAt} fallbackNowMs={FAKE_TEMP_SESSION_NOW_MS} />
        ) : null}
        {hostedSnap.active && hostedSnap.gate === "ready" ? <HostedPrimaryHubOfflineBanner /> : null}
        {ui.mode !== "threads" && !(ui.mode === "bots" && bot !== null) ? <WorkspaceStatusBannerFallback /> : null}
        {!showsDisconnected && !isHostedLive ? <DesktopHostDownBanner /> : null}
        <div style={hostedSnap.active ? { flex: 1, minHeight: 0, position: "relative" } : { display: "contents" }}>
          {ui.mode === "settings"
            ? <RootErrorBoundary key="settings" route={recoveryRoute}>{screen}<ConfirmUpdateWorkspace onOpenAboutUpdates={() => { setSettingsHash("#app-updates"); setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_ABOUT_PATH, settingsSearch: withPreservedScope(s.settingsSearch) })); }} /></RootErrorBoundary>
            : <LazyRouteBoundary route={recoveryRoute}>{screen}<ConfirmUpdateWorkspace onOpenAboutUpdates={() => { setSettingsHash("#app-updates"); setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_ABOUT_PATH, settingsSearch: withPreservedScope(s.settingsSearch) })); }} /></LazyRouteBoundary>}
        </div>
        {!scene && !isHostedLive && !workspaceBlocked ? <DevImportOfferBanner /> : null}
        {!scene && !isHostedLive && !workspaceBlocked && !initialAccountPending ? <><FirstRunIdentityGate onHome={openGoatHome} /><CodeJoinGate /></> : null}
        {commandPalette}
        <HelpDocsDialog open={helpDialogs.helpOpen} topic={helpDialogs.helpTopic} onOpenSettings={(path, hash) => { setSettingsHash(hash ?? ""); setUi((s) => ({ mode: "settings", settingsPath: path, settingsSearch: withPreservedScope(s.settingsSearch) })); }} />
        <ReportProblemDialog open={helpDialogs.reportOpen} activeThreadId={activeReportThreadId} build={reportBuildStamp} />
        <KeyboardShortcutsDialog open={shortcutsHelpOpen} onOpenSettings={() => { setSettingsHash(""); setUi((s) => ({ mode: "settings", settingsPath: SETTINGS_KEYBINDINGS_PATH, settingsSearch: withPreservedScope(s.settingsSearch) })); }} />
      </div>
      {!scene && !isHostedLive ? <CodeJoinDock /> : null}
      {isHostedLive ? null : <>{!scene || scene === "account-join-dock" ? <AccountJoinDock /> : null}<MachineCheckDialog /></>}
      {!authGateBlocking && hostedOverlayKind !== null ? <div data-hosted-overlay-scroll="" style={{ height: "100%", overflowY: "auto" }}><HostedFullScreenOverlay kind={hostedOverlayKind} isHostedLive={isHostedLive} setAuthGateDismissed={setAuthGateDismissed} /></div> : null}
      {hostedAuthGateSnap ? <DeferredCloudAuthGate forceVisible hideLocalSkip snapshotOverride={hostedAuthGateSnap} onHostedSignIn={(provider) => startHostedProviderSignIn(provider)} />
        : authGateEligible && !authGateDismissed && authGateMounted ? <DeferredCloudAuthGate key={cloudAccountSnap.data?.account?.accountId ?? "anon"} forceVisible={isForcedAuthGate} onUnlocked={() => setAuthGateDismissed(true)} /> : null}
      <WorkspaceCardSync ui={ui} setUi={setUi} rows={rows} />
      <LiveVoiceWorkspaceShell client={client} activeThreadId={activeReportThreadId} activeBotId={bot?.botId ?? null} activeBotName={bot?.name ?? null} activeBotChatKey={bot ? botThreadKey(bot) : null} workspaceBlocked={workspaceBlocked} onOpenVoiceSettings={() => { setSettingsHash("#voice"); setUi((s) => ({ mode: "settings", settingsPath: "/settings/general", settingsSearch: withPreservedScope(s.settingsSearch) })); }} onOpenThread={(threadId) => setUi({ mode: "threads", threadId })} />
      <V1Boundary style={{ display: "contents", ["--workspace-topbar-height" as string]: "28px" }}>
        {sharedSidebarWidth.probe}
      </V1Boundary>
    </div>
  );
}
