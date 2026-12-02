import { openPaletteProject } from "./v1/seam/goat2/palette/openPaletteProject.ts";
import { PermissionsSettingsMain, SETTINGS_PERMISSIONS_PATH, permissionsAvailable } from "./settings/PermissionsPage.tsx";
// GOAT 2 web UI. Layout and every visual value come from the Paper boards through generated parts
// (src/paper/parts.tsx, scripts/paper-parts.py); this file only wires data and interaction.
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import { ProviderGlyph } from "@goat2/provider-icons";
import * as P from "./paper/parts.tsx";
import { useClient, useHostContext, useHostSelector, useThread, useThreadView } from "./host/HostProvider.tsx";
import { useHostProjects } from "./host/useHostProjects.ts";
import { useComposerDock } from "./requests/useDock.tsx";
import { botRows, workerThreads, type BotRowData } from "./host/store.ts";
import type { ThreadCard, TurnItem } from "./host/wire.ts";
import { plannedProps } from "./planned/Planned.tsx";
import { addToRail, moveRailItem, removeFromRail, resetRailPrefs, setRailItemShown, useUi, type UiStore } from "./ui-state/uiState.ts";
import { useResponsiveSidebar } from "./ui-state/useNarrowViewport.ts";
import { bindUiHistory } from "./ui-state/history.ts";
import { isImeComposingEvent } from "./ui-state/ime.ts";
import { dispatchDailyShortcut, subscribeModelPickerToggle } from "./ui-state/v1ShortcutsDispatch.ts";
import { resolveV1Navigation } from "./ui-state/v1Navigation.ts";
import { useReadBaselines } from "./threads/useReadBaselines.ts";
import { clock, duration, shortTime } from "./lib/format.ts";
import { botChatRows } from "./bot-home/botChatRows.ts";
import { addComposerFolders, notifyFileAttachmentsUnavailable, useThreadRightPanel, V1ThreadRightPanel } from "@v1/surfaces";
import { Face } from "./bot-home/Face.tsx";
import { BotOverviewTasks } from "./bot-home/BotOverviewTasks.tsx";
import { NowStrip } from "./bot-home/NowStrip.tsx";
import { nowItems } from "./bot-home/nowItems.ts";
import { cardNeedsYouCount, needsYouCount } from "./requests/needsYouCount.ts";
import { RAIL_WIDTH, TITLEBAR_INSET_LEFT, TopBar, TopBarTitle } from "./shell/TopBar.tsx";
import { RailThreadsButton } from "./shell/RailThreadsButton.tsx";
import { RailDestinationTooltip } from "./shell/RailDestinationTooltip.tsx";
import { mergeProps } from "@base-ui/react/merge-props";
import { FaceGallery, type RenderFace } from "@goat2/bot-face";
import { NewBotDialog } from "./bot-home/NewBot.tsx";
import { ThreadMode } from "./threads/ThreadMode.tsx";
import { QueuedMessages } from "./threads/QueuedMessages.tsx";
import { WorkerPanel } from "./bot-home/WorkerPanel.tsx";
import { SETTINGS_ARCHIVED_PATH, SETTINGS_CHANNELS_PATH, SETTINGS_GENERAL_PATH, SETTINGS_GOAT_BOT_PATH, SETTINGS_INTEGRATIONS_PATH, SETTINGS_PROVIDERS_PATH, SETTINGS_PROJECTS_PATH, SETTINGS_ROUTINES_PATH, SETTINGS_SECRETS_PATH, SETTINGS_SOURCE_CONTROL_PATH } from "./settings/SettingsMode.tsx";
import { ProjectsSettingsMain } from "./settings/ProjectsSettingsPage.tsx";
import { SourceControlSettingsMain } from "./settings/SourceControlSettingsPage.tsx";
import { ChannelsSettingsMain } from "./settings/ChannelsSettingsPage.tsx";
import { SecretsSettingsMain } from "./settings/SecretsSettingsPage.tsx";
import { RoutinesGlobalSettingsMain, RoutinesSettingsMain } from "./settings/RoutinesSettingsPage.tsx";
import { SettingsNav, settingsSection, settingsSectionDisplayLabel } from "./settings/SettingsNav.tsx";
import { PlannedSettingsPage } from "./settings/PlannedSettingsPage.tsx";
import { GeneralSettingsMain } from "./settings/GeneralSettingsPage.tsx";
import { AccountSettingsMain, SETTINGS_ACCOUNT_PATH } from "./settings/AccountSettingsPage.tsx";
import { AppearanceSettingsMain, SETTINGS_APPEARANCE_PATH } from "./settings/AppearanceSettingsPage.tsx";
import { ComputerUseSettingsMain, SETTINGS_COMPUTER_USE_PATH } from "./settings/ComputerUseSettingsPage.tsx";
import { DeveloperSettingsMain, SETTINGS_DEVELOPER_PATH } from "./settings/DeveloperSettingsPage.tsx";
import { NotificationsSettingsMain, SETTINGS_NOTIFICATIONS_PATH } from "./settings/NotificationsPage.tsx";
import { SETTINGS_VOICE_PATH, VoiceSettingsMain } from "./settings/VoiceSettingsPage.tsx";
import { SETTINGS_KEYBINDINGS_PATH, ShortcutsSettingsMain } from "./settings/ShortcutsSettingsPage.tsx";
import { SETTINGS_STORAGE_PATH, StorageSettingsMain } from "./settings/StorageSettingsPage.tsx";
import { MemorySettingsMain, SETTINGS_MEMORY_PATH } from "./settings/MemorySettingsPage.tsx";
import { SETTINGS_SNAP_SHOT_PATH, SnapShotSettingsMain } from "./settings/SnapShotSettingsPage.tsx";
import { useMemoryDreamReview } from "./settings/memory/useMemoryDreamReview.ts";
import { AboutSettingsMain, SETTINGS_ABOUT_PATH } from "./settings/AboutSettingsPage.tsx";
import { ThreadNotifications } from "./notifications/ThreadNotifications.tsx";
import { collapseV1CapabilityContextForDraft, connectAppearanceHost, connectSnoozeSettings, createV1ThreadChipInsertion, expandV1CapabilityChipsForSend, Goat2BrowserHost, installProviderPort, installDiskUsagePort, installCleanupPort, installStorageCleanupSettingsWrite, installWorkspaceRestorePort, WorkspaceRestoreBanner, V1WorktreeCleanupNotice, V1DiskPressureNotificationCoordinator, isGoat2RailCustomized, openCommandPalette, openThreadPullRequestsList, RailAccountMenu, RailMorePopover, resolveGoat2RailDestinations, resolveHostThreadSearcher, setV1Location, setV1Navigator, SidebarResizeHandle, SkillsMcpSettingsScreen, toggleThreadRightPanel, useComposerAttachmentUploads, useFollowUpBehavior, useForgeCapability, usePublishHostProjects, useSidebarActivityShortcutLabel, useSidebarActivityToggle, useThreadSidebarWidth, useV1ComposerTriggers, useV1InboxSummary, useV1ThreadComposerState, V1AppRootOverlay, V1Boundary, V1BotFaceAt, V1BotMarkdown, V1CommandPalette, V1ComposerEditor, V1ComposerStashBadge, V1ComposerStashMenu, V1ComposerTriggerMenu, V1InboxScreen, V1ThreadComposer, V1ThreadTimeline, type Goat2RailDestinationId, type RailMoreDestinationEntry, type V1ComposerEditorHandle, type V1DroppedThreadContextRef } from "@v1/surfaces";
import { ContextUsageRing } from "./threads/ContextUsageRing.tsx";
import { deriveStatusBanners, StatusBanners } from "./threads/StatusBanners.tsx";
import { useProviderUsage } from "./agents/useProviderUsage.ts";
import { FleetMode } from "./fleet/FleetMode.tsx";
import { UsageMode } from "./usage/UsageMode.tsx";
import { MachinesSettingsMain, SETTINGS_MACHINES_PATH } from "./settings/MachinesSettingsPage.tsx";
import { ArchivedThreadsMain } from "./settings/ArchivedThreadsPage.tsx";
import { InboxBridge } from "./inbox/InboxBridge.tsx";
import { DEFAULT_SELECTION, ModelChip, modelChangePending, useBotModelChange, type Selection } from "./providers/ModelChip.tsx";
import { hostProviderPort, type HostProviderPort } from "./providers/hostProviderPort.ts";
import { ProvidersProvider, useProviderEntries } from "./providers/context.tsx";
import { ProvidersMode } from "./providers/ProvidersMode.tsx";
import { setProvidersOpener } from "./providers/navigation.ts";
import { BotSettingsMain } from "./providers/BotSettings.tsx";
import { followUpModeOf, followUpSendButtonLabels } from "./host/followUpMode.ts";
import { useDesktopBridges } from "./desktop/useDesktopBridges.ts";
import { appendSnapShotContextToMessage } from "./desktop/snapShot.ts";
import { startTrayMenuFeed } from "./desktop/trayMenuFeed.ts";
import { t as webTForLocale, useWebLocale, useWebT } from "./i18n/index.ts";

const btn = (label: string, onClick: () => void, extra: P.El = {}): P.El => ({
  role: "button", tabIndex: 0, "aria-label": label, onClick, onKeyDown: (e) => { if (isImeComposingEvent(e)) return; if (e.key === "Enter" || e.key === " ") { e.preventDefault(); onClick(); } }, ...extra,
});

function railTrigger(original: P.El, trigger: P.El): P.El {
  const { title: _title, ...rest } = original;
  return mergeProps<"div">(trigger, { role: "button", tabIndex: 0, ...rest }) as P.El;
}

function sortBots(rows: BotRowData[]) {
  const rank = (r: BotRowData) => (r.role === "main" ? 0 : r.state === "working" ? 1 : 2);
  return rows.map((r, i) => ({ r, i })).sort((a, b) => rank(a.r) - rank(b.r) || a.i - b.i).map((x) => x.r);
}

/** A rail bot's badge: the open items waiting on the person in its session thread (docs/structure/71 §5, per request). */
const railCount = (r: BotRowData) => (r.card ? cardNeedsYouCount(r.card) : r.state === "needs-you" ? 1 : 0);

export function App({ ui: store, scene }: { ui: UiStore; scene: string | null }) {
  if (scene === "2D0-1") return <div style={{ height: "100%", overflow: "auto" }}><FaceGallery renderFace={(face, size, state) => <GalleryFace face={face} size={size} state={state} />} /></div>;
  // The inbox bridge stays mounted in every mode: the rail count and the inbox read it (gap G6).
  // Thread notifications run in every mode too (P5-N; v1 starts them at app start).
  // Built-in browser tabs are hosted once at the app root (P3-B; v1 mounts ElectronBrowserHost at its root): a tab's
  // <webview> keeps its page while its panel tab is hidden or another thread is open.
  // App-root overlays (ToastProvider, AnchoredToastProvider, ConfirmDialogHost) stay mounted across every mode inside
  // a sibling [data-v1] boundary, while a non-DOM context tells sub-screens on render 1 not to mount duplicate toasts.
  return <WithProviders><V1AppRootOverlay><InboxBridge /><NotificationsMount ui={store} />
    {/* v1 routes/__root.tsx:273-274: keep disk and cleanup notices mounted in every mode. */}
    <V1Boundary style={{ display: "contents" }}><V1DiskPressureNotificationCoordinator /><V1WorktreeCleanupNotice /></V1Boundary>
    <V1Boundary data-browser-host-root="" style={{ display: "contents" }}><Goat2BrowserHost /></V1Boundary>
    <Workspace ui={store} scene={scene} /></V1AppRootOverlay></WithProviders>;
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
    installWorkspaceRestorePort({ status: (threadId) => client.getThreadWorkspaceStatus(threadId), restore: (threadId, mode) => client.restoreThreadWorkspace(threadId, mode) });
    installCleanupPort({
      watch: (cb) => client.watchStorageCleanup(cb),
      respond: async (input) => { const result = await client.respondWorktreeCleanupPreview(input); if (!result.ok) throw new Error(result.error?.message ?? "Worktree cleanup failed."); },
    });
    // P5-U: the snooze menu and Settings > General snooze rows read the host's snooze settings (C5-32).
    const stopSnoozeSettings = connectSnoozeSettings(client);
    // Sync appearance theme mode, palettes, and custom/environment themes with host appearance state (localStorage cache fallback).
    const stopAppearanceHost = connectAppearanceHost(client);
    installStorageCleanupSettingsWrite(async (patch) => { const result = await client.updateStorageCleanupSettings(patch); if (!result.ok) throw new Error(result.error?.message ?? "Worktree cleanup settings failed."); });
    setPort(p);
    return () => { stopAppearanceHost(); stopSnoozeSettings(); installDiskUsagePort(null); installStorageCleanupSettingsWrite(null); installWorkspaceRestorePort(null); installCleanupPort(null); installProviderPort(null); setPort(null); p.dispose(); };
  }, [client]);
  return <ProvidersProvider port={port}>{children}</ProvidersProvider>;
}

function Workspace({ ui: store, scene }: { ui: UiStore; scene: string | null }) {
  const dreamReview = useMemoryDreamReview();
  const locale = useWebLocale();
  const webT = useWebT();
  const [ui, setUi] = useUi(store);
  // Back / forward (v1 HistoryNavigationButtons) walk the places the person went (ui-state/history.ts).
  useEffect(() => bindUiHistory(store), [store]);
  // Thread read baselines in every mode (threads/readState.ts).
  useReadBaselines(ui, setUi);
  // v1 decision inbox summary (gap G6): the rail's Inbox count is the requests waiting on the person.
  const inbox = useV1InboxSummary();
  // Cards and bots only: streamed text in an open thread does not re-render the workspace.
  const hostState = useHostSelector((s) => s.state, (a, b) => a.cards === b.cards && a.bots === b.bots);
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
    setProvidersOpener((target) => setUi({ mode: "settings", settingsPath: SETTINGS_PROVIDERS_PATH,
      settingsSearch: target.view ? { view: target.view } : target.instanceId ? { instanceId: target.instanceId } : {} }));
    return () => setProvidersOpener(null);
  }, [setUi]);
  // Where lifted v1 code navigates (v1 useNavigate / Link): settings paths open Settings (bare /settings -> General,
  // /settings/connections -> Machines), /projects/<key> opens Projects settings, /fleet opens Fleet, /decisions opens
  // Inbox, and "/<environmentId>/<threadId>" opens the thread (or its bot if it is a bot's home thread).
  const [settingsHash, setSettingsHash] = useState("");
  useEffect(() => {
    setV1Navigator((to) => {
      const cur = shortcutStateRef.current;
      const patch = resolveV1Navigation(to, { bots: cur.rows, projects: cur.projects });
      if (patch) {
        setSettingsHash(to.hash ?? "");
        setUi(patch);
      }
    });
  }, [setUi]);
  // Where lifted v1 code reads it is (v1 useLocation): the open settings page, so v1 settings parts (page lead, search
  // targets) follow the GOAT 2 frame instead of the seam's default /settings/providers.
  const settingsPath = ui.mode === "settings" ? ui.settingsPath ?? SETTINGS_PROVIDERS_PATH : null;
  const settingsSearch = ui.mode === "settings" ? ui.settingsSearch : undefined;
  useEffect(() => {
    if (settingsPath !== null) {
      setV1Location({ pathname: settingsPath, hash: settingsHash, search: settingsSearch ?? {} });
    }
  }, [settingsPath, settingsSearch, settingsHash]);
  const rows = useMemo(() => botRows(hostState), [hostState]);
  useDesktopBridges({
    cards: hostState.cards,
    rows,
    activeThreadId: ui.mode === "threads" ? ui.threadId : null,
    setUi,
  });
  const main = rows.find((r) => r.role === "main") ?? null;
  const bot = rows.find((r) => r.botId === ui.botId) ?? main;
  /** The bot whose settings page is open (?botId=, else the main bot). */
  const settingsBot = rows.find((r) => r.botId === ui.settingsSearch?.botId) ?? main;
  const needsCount = rows.filter((r) => railCount(r) > 0).length;
  const [railSearch, setRailSearch] = useState(false);
  const railMoreRef = useRef<HTMLDivElement>(null);
  const [newBot, setNewBot] = useState(scene === "2PU-1");
  const [botDiffThreadId, setBotDiffThreadId] = useState<string | null>(null);
  const botDiffPanel = useThreadRightPanel(botDiffThreadId);
  const openPalette = useCallback(() => openCommandPalette(), []);

  const toggleDesktopSidebar = useCallback(() => setUi((s) => ({ sidebarOpen: !s.sidebarOpen })), [setUi]);
  const responsiveSidebar = useResponsiveSidebar(ui.sidebarOpen, toggleDesktopSidebar);
  const toggleSidebar = responsiveSidebar.toggle;
  const closeSidebarOverlay = responsiveSidebar.closeOverlay;
  const toggleDesktopRightPanel = useCallback(() => { setBotDiffThreadId(null); setUi((s) => ({ panelOpen: !s.panelOpen })); }, [setUi]);
  const responsiveRightPanel = useResponsiveSidebar(ui.panelOpen, toggleDesktopRightPanel);
  const toggleBotRightPanel = responsiveRightPanel.toggle;
  const closeRightPanelOverlay = responsiveRightPanel.closeOverlay;
  const modeHasSidebar = ui.mode !== "inbox" && ui.mode !== "usage" && ui.mode !== "routines";
  useEffect(() => {
    if (ui.mode !== "bots") closeRightPanelOverlay();
    if (!modeHasSidebar) closeSidebarOverlay();
  }, [closeRightPanelOverlay, closeSidebarOverlay, modeHasSidebar, ui.mode]);
  const globalNeedsYouCount = needsYouCount(Object.values(hostState.cards));
  const sharedSidebarWidth = useThreadSidebarWidth({
    insetLeft: TITLEBAR_INSET_LEFT,
    railWidth: RAIL_WIDTH,
    bellCount: globalNeedsYouCount,
  });
  const sidebarActivity = useSidebarActivityToggle();
  const sidebarActivityShortcutLabel = useSidebarActivityShortcutLabel();
  const sidebarActivityRef = useRef(sidebarActivity);
  sidebarActivityRef.current = sidebarActivity;
  const expandedWithSidebar = responsiveSidebar.inlineOpen && modeHasSidebar;
  const shortcutStateRef = useRef({
    ui,
    rows,
    main,
    bot,
    cards: hostState.cards,
    projects,
    rightPanelOpen: responsiveRightPanel.effectiveOpen,
    rightPanelOverlayOpen: responsiveRightPanel.overlayOpen,
  });
  shortcutStateRef.current = {
    ui,
    rows,
    main,
    bot,
    cards: hostState.cards,
    projects,
    rightPanelOpen: responsiveRightPanel.effectiveOpen,
    rightPanelOverlayOpen: responsiveRightPanel.overlayOpen,
  };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      dispatchDailyShortcut(e, {
        state: shortcutStateRef.current,
        client,
        setUi,
        toggleSidebar: () => {
          const mode = shortcutStateRef.current.ui.mode;
          if (mode !== "inbox" && mode !== "usage" && mode !== "routines") toggleSidebar();
        },
        toggleSidebarActivity: () => {
          void sidebarActivityRef.current.toggleActivity();
        },
        toggleBotRightPanel,
        closeRightPanelOverlay,
      });
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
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
    <span data-build-stamp="" title={`${build.branch} · built ${build.builtAt}`} style={{ color: "var(--goat2-faint, #8F8F8F)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 11, lineHeight: "16px", marginRight: 8, whiteSpace: "nowrap" }}>
      {build.commit.slice(0, 7)}{build.dirty ? "+" : ""} · {build.branch}
    </span>
  ) : demo ? (
    <span data-demo-tag="" title={webT("app.demoTooltip")} style={{ color: "var(--goat2-faint, #8F8F8F)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 11, lineHeight: "16px", marginRight: 8, padding: "0 6px", borderRadius: 4, background: "var(--goat2-surface-muted, #F3F3F3)" }}>{import.meta.env.VITE_GOAT2_COMMIT ? webT("app.demoCommit", { commit: import.meta.env.VITE_GOAT2_COMMIT }) : webT("app.demo")}</span>
  ) : null;
  const renderTopBar = (title: ReactNode, actions: ReactNode = stamp, showBell = false) => (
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
      actions={actions}
    />
  );
  const botTopBar = renderTopBar(
    bot ? <P.TopTitle face={<Face bot={bot} size={20} live />} name={bot.name} button={{}} /> : null,
    <P.TopActions split={plannedProps("multiplexer")} share={plannedProps("share")} stamp={stamp}
      panel={btn(webT("nav.toggleRightPanel"), toggleBotRightPanel, { "aria-pressed": responsiveRightPanel.effectiveOpen, "data-active": responsiveRightPanel.effectiveOpen })} />,
  );

  const forgeEnabled = useForgeCapability(client);
  const resolvedRailDestinations = useMemo(() => {
    const base = resolveGoat2RailDestinations(ui.railPrefs, { pullRequestsSupported: forgeEnabled });
    const explicitlyHidden = ui.railPrefs?.hidden?.includes("scheduled") ?? false;
    return base.map((item) =>
      item.id === "scheduled" && !explicitlyHidden ? { ...item, shown: true } : item,
    );
  }, [forgeEnabled, ui.railPrefs]);
  const railCustomized = useMemo(
    () => isGoat2RailCustomized(ui.railPrefs, { pullRequestsSupported: forgeEnabled }),
    [forgeEnabled, ui.railPrefs],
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
              title: webTForLocale("nav.usageShortcut", undefined, locale),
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
        setUi({ mode: "threads" });
        openThreadPullRequestsList(ui.threadId);
      } : () => {},
      renderRailItem: (trigger) => forgeEnabled ? (
        <P.RailPulls
          key="pullRequests"
          button={railTrigger(btn(webTForLocale("nav.pullRequests", undefined, locale), () => {
            setUi({ mode: "threads" });
            openThreadPullRequestsList(ui.threadId);
          }), trigger)}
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
      onOpen: () => setUi({ mode: "settings", settingsPath: SETTINGS_MEMORY_PATH, settingsSearch: {} }),
      renderRailItem: (trigger) => <P.RailMemory key="memory" button={railTrigger(btn(webTForLocale("nav.memory", undefined, locale), () => setUi({ mode: "settings", settingsPath: SETTINGS_MEMORY_PATH, settingsSearch: {} })), trigger)} />,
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
      onOpen: () => setUi({ mode: "fleet" }),
      renderRailItem: (trigger) => (
        <P.RailMachines
          key="fleet"
          button={railTrigger(btn(
            webTForLocale("nav.fleet", undefined, locale),
            () => setUi({ mode: "fleet" }),
            {
              "data-active": ui.mode === "fleet",
              title: webTForLocale("nav.fleet", undefined, locale),
              ...(ui.mode === "fleet" ? { "aria-current": "page" as const } : {}),
            },
          ), trigger)}
        />
      ),
    },
  }), [forgeEnabled, inbox.count, locale, setUi, ui.mode, ui.settingsPath, ui.threadId]);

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
              <RailDestinationTooltip label={item.id === "usage" ? webTForLocale("nav.usageShortcut", undefined, locale) : railDestinationMeta[item.id].label}>{(trigger) => railDestinationMeta[item.id].renderRailItem(trigger)}</RailDestinationTooltip>
            </div>
          ))}
        </div>
      }
      bottom={
        <RailAccountMenu
          active={ui.mode === "settings"}
          build={build ? `${build.commit.slice(0, 7)}${build.dirty ? "+" : ""} · ${build.branch}` : demo ? "Demo" : null}
          settingsPath={ui.settingsPath ?? SETTINGS_GENERAL_PATH}
          onOpen={(path) => setUi({ mode: "settings", settingsPath: path, settingsSearch: {} })}
        />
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

  const sidebar = responsiveSidebar.effectiveOpen
    ? wrapFrameSidebar(
        <BotSidebar
          rows={rows}
          ui={ui}
          setUi={setUi}
          onNewBot={() => {
            setNewBot(true);
            if (responsiveSidebar.overlayOpen) responsiveSidebar.closeOverlay();
          }}
          onOpenPalette={() => openPalette()}
          onSelectBot={() => {
            if (responsiveSidebar.overlayOpen) responsiveSidebar.closeOverlay();
          }}
        />,
      )
    : null;
  const botRightPanelContent = bot && responsiveRightPanel.effectiveOpen
    ? (ui.panelThreadId
        ? <WorkerPanel threadId={ui.panelThreadId} onBack={() => setUi({ panelThreadId: null })} onOpen={() => { responsiveRightPanel.closeOverlay(); setUi((s) => ({ mode: "threads", threadId: s.panelThreadId, panelThreadId: null })); }} />
        : bot.threadId && botDiffThreadId === bot.threadId && botDiffPanel.open
          ? <V1Boundary style={{ display: "flex", flexDirection: "column", height: "100%" }}><button type="button" onClick={() => setBotDiffThreadId(null)}>Back to overview</button><V1ThreadRightPanel threadId={bot.threadId} cwd={bot.card?.engine.cwd ?? null} container={null} /></V1Boundary>
          : <Overview bot={bot} scene={scene} onOpenTask={(id) => setUi({ panelThreadId: id })} onOpenMemory={() => setUi({ mode: "settings", settingsPath: SETTINGS_MEMORY_PATH, settingsSearch: {} })} onEdit={() => { responsiveRightPanel.closeOverlay(); setUi({ mode: "settings", settingsPath: SETTINGS_GOAT_BOT_PATH, settingsSearch: { botId: bot.botId } }); }} />)
    : null;
  const botRightPanel = !botRightPanelContent ? null : responsiveRightPanel.overlayOpen ? (
    <>
      <div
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
      />
      <div
        data-right-panel-overlay="true"
        style={{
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
        {botRightPanelContent}
      </div>
    </>
  ) : botRightPanelContent;
  const mainArea = bot
    ? <P.Main chat={<BotChat key={bot.botId} bot={bot} onOpenTask={(id) => { setUi({ panelThreadId: id, panelOpen: true }); responsiveRightPanel.openOverlay(); }} onShowTurnDiff={() => { setBotDiffThreadId(bot.threadId); setUi({ panelThreadId: null, panelOpen: true }); responsiveRightPanel.openOverlay(); }} onOpenComputerUseSettings={() => setUi({ mode: "settings", settingsPath: SETTINGS_COMPUTER_USE_PATH, settingsSearch: {} })} />} panel={botRightPanel} />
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
    activePaletteThreadId ? (hostState.cards[activePaletteThreadId]?.engine.cwd ?? null) : null;

  const commandPalette = (
    <V1CommandPalette
      browse={async (partialPath, cwd) => {
        const r = await client.command({ type: "browse_directory", partialPath, ...(cwd ? { cwd } : {}) });
        return (r.ok ? r.value?.directoryBrowse : undefined) ?? { error: r.error ?? { message: webT("app.hostRefused") } };
      }}
      openProjectFolder={(workspaceRoot, options) => openPaletteProject(client, workspaceRoot, options)}
      cards={() => shortcutStateRef.current.cards}
      openThread={(threadId) => setUi({ mode: "threads", threadId })}
      openNewThread={() => setUi({ mode: "threads", threadId: null })}
      openBot={(botId) => setUi({ mode: "bots", botId, panelThreadId: null })}
      projectsUnavailable={() => projectsUnavailableRef.current}
      searcher={hostSearcher}
      connected={connection === "open"}
      bots={paletteBots}
      cwd={activePaletteCwd}
      activeThreadId={activePaletteThreadId}
      onToggleRightPanel={() => {
        if (shortcutStateRef.current.ui.mode === "threads") {
          toggleThreadRightPanel(shortcutStateRef.current.ui.threadId);
        } else {
          toggleBotRightPanel();
        }
      }}
    />
  );

  let screen: ReactNode;
  if (ui.mode === "routines") {
    screen = (
      <P.Frame
        top={renderTopBar(<TopBarTitle>{webT("nav.routines")}</TopBarTitle>, stamp)}
        rail={rail}
        sidebar={null}
        main={
          <RoutinesSettingsMain
            onOpenThread={(threadId) => {
              const botRow = rows.find((r) => r.threadId === threadId);
              setUi(
                botRow
                  ? { mode: "bots", botId: botRow.botId, panelThreadId: null }
                  : { mode: "threads", threadId },
              );
            }}
          />
        }
      />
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
      <FleetMode ui={ui} setUi={setUi} rail={rail} sidebarOpen={responsiveSidebar.effectiveOpen} wrapSidebar={wrapFrameSidebar}
        onDismissOverlay={responsiveSidebar.overlayOpen ? responsiveSidebar.closeOverlay : undefined}
        top={renderTopBar(<TopBarTitle>{webT("nav.fleet")}</TopBarTitle>)} />
    );
  } else if (ui.mode === "usage") {
    screen = (
      <UsageMode setUi={setUi} rail={rail} cards={hostState.cards} bots={rows}
        top={renderTopBar(<TopBarTitle>{webT("nav.usage")}</TopBarTitle>)} />
    );
  } else if (ui.mode === "inbox") {
    screen = (
      <P.Frame top={renderTopBar(<TopBarTitle>{webT("nav.inbox")}</TopBarTitle>, stamp)} rail={rail} sidebar={null}
        main={<V1Boundary data-inbox-main="" style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, height: "100%" }}>
          {/* An item opens where it is answered (docs/structure/71, 70): a bot's own thread in bot home, any other in thread mode. */}
          <V1InboxScreen onOpenThread={(threadId) => {
            const bot = rows.find((r) => r.threadId === threadId);
            setUi(bot ? { mode: "bots", botId: bot.botId, panelThreadId: null } : { mode: "threads", threadId });
          }} />
        </V1Boundary>} />
    );
  } else if (ui.mode === "settings") {
    const activeSettingsSection = settingsSection(ui.settingsPath ?? SETTINGS_PROVIDERS_PATH);
    const activeSettingsLabel = activeSettingsSection
      ? settingsSectionDisplayLabel(activeSettingsSection, locale, webT)
      : webT("settings.section.providers");
    const top = renderTopBar(
      <TopBarTitle>{webT("settings.topbar.breadcrumb", { section: activeSettingsLabel })}</TopBarTitle>,
    );
    const settingsNav = (
      <SettingsNav
        path={ui.settingsPath ?? SETTINGS_PROVIDERS_PATH}
        memoryReviewPending={dreamReview.proposal !== null}
        onOpen={(path) => {
          setUi({ settingsPath: path, settingsSearch: {} });
          if (responsiveSidebar.overlayOpen) responsiveSidebar.closeOverlay();
        }}
      />
    );
    const settingsSidebar = responsiveSidebar.effectiveOpen ? wrapFrameSidebar(settingsNav) : null;
    screen = (
      ui.settingsPath === SETTINGS_GOAT_BOT_PATH
        ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<BotSettingsPage bot={settingsBot} />} />
        : ui.settingsPath === SETTINGS_GENERAL_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={
              <GeneralSettingsMain
                hash={settingsHash}
                railCustomized={railCustomized}
                onResetRail={() => setUi(resetRailPrefs())}
                onOpenSettings={(path, hash) => {
                  setSettingsHash(hash ?? "");
                  setUi({ settingsPath: path, settingsSearch: {} });
                }}
              />
            } />
        : ui.settingsPath === SETTINGS_ACCOUNT_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<AccountSettingsMain cloudAuthEnabled={false} onOpenMachines={() => setUi({ settingsPath: SETTINGS_MACHINES_PATH, settingsSearch: {} })} />} />
        : ui.settingsPath === SETTINGS_APPEARANCE_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<AppearanceSettingsMain />} />
        : ui.settingsPath === SETTINGS_COMPUTER_USE_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<ComputerUseSettingsMain onOpenPermissions={() => setUi({ settingsPath: SETTINGS_PERMISSIONS_PATH, settingsSearch: {} })} onOpenThread={(threadId) => {
              const bot = rows.find((r) => r.threadId === threadId);
              const card = hostState.cards[threadId];
              const botId = bot?.botId ?? (card?.kind === "bot" ? card.botId : null);
              setUi(botId ? { mode: "bots", botId, panelThreadId: null } : { mode: "threads", threadId });
            }} />} />
        : ui.settingsPath === SETTINGS_INTEGRATIONS_PATH
        ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={
            <V1Boundary data-settings-page="integrations" style={{ backgroundColor: "var(--background)", display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0, overflow: "auto", paddingBlock: 28 }}>
              <SkillsMcpSettingsScreen />
            </V1Boundary>} />
        : ui.settingsPath === SETTINGS_PERMISSIONS_PATH && permissionsAvailable()
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<PermissionsSettingsMain onOpenComputerUse={() => setUi({ settingsPath: SETTINGS_COMPUTER_USE_PATH, settingsSearch: {} })} />} />
        : ui.settingsPath === SETTINGS_NOTIFICATIONS_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<NotificationsSettingsMain />} />
        : ui.settingsPath === SETTINGS_VOICE_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<VoiceSettingsMain />} />
        : ui.settingsPath === SETTINGS_KEYBINDINGS_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<ShortcutsSettingsMain hash={settingsHash} />} />
        : ui.settingsPath === SETTINGS_ABOUT_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<AboutSettingsMain />} />
        : ui.settingsPath === SETTINGS_MACHINES_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar}
              main={<MachinesSettingsMain
                machineId={ui.settingsSearch?.machine ?? null}
                hash={settingsHash}
                subpage={ui.settingsSearch?.subpage === "home" || ui.settingsSearch?.subpage === "relay" ? ui.settingsSearch.subpage : undefined}
                onSelect={(machine) => { setSettingsHash(""); setUi({ settingsSearch: { machine } }); }}
                onSubpageChange={(subpage) => {
                  setSettingsHash(subpage ? `#${subpage}` : "");
                  setUi((s) => {
                    const nextSearch: Record<string, string> = {};
                    if (s.settingsSearch?.machine) nextSearch.machine = s.settingsSearch.machine;
                    if (subpage) nextSearch.subpage = subpage;
                    return { settingsSearch: nextSearch };
                  });
                }}
              />} />
        : ui.settingsPath === SETTINGS_SOURCE_CONTROL_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<SourceControlSettingsMain />} />
        : ui.settingsPath === SETTINGS_CHANNELS_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<ChannelsSettingsMain />} />
        : ui.settingsPath === SETTINGS_ROUTINES_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<RoutinesGlobalSettingsMain onOpenRoutines={() => setUi({ mode: "routines" })} />} />
        : ui.settingsPath === SETTINGS_SECRETS_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<SecretsSettingsMain />} />
        : ui.settingsPath === SETTINGS_ARCHIVED_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<ArchivedThreadsMain onDeleted={(threadId) => setUi((s) => (s.threadId === threadId ? { threadId: null } : {}))} />} />
        : ui.settingsPath === SETTINGS_PROJECTS_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar}
              main={<ProjectsSettingsMain projectId={ui.settingsSearch?.projectId ?? null} onSelect={(projectId) => setUi({ settingsSearch: { projectId } })} />} />
        : ui.settingsPath === SETTINGS_STORAGE_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<StorageSettingsMain hash={settingsHash} />} />
        : ui.settingsPath === SETTINGS_MEMORY_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<MemorySettingsMain onOpenThread={(threadId) => setUi({ mode: "threads", threadId })} />} />
        : ui.settingsPath === SETTINGS_SNAP_SHOT_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<SnapShotSettingsMain />} />
        : ui.settingsPath === SETTINGS_DEVELOPER_PATH
          ? <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<DeveloperSettingsMain />} />
        : (ui.settingsPath ?? SETTINGS_PROVIDERS_PATH) === SETTINGS_PROVIDERS_PATH
          ? <ProvidersMode ui={ui} setUi={setUi} top={top} rail={rail} nav={settingsNav} sidebar={settingsSidebar} />
          : <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<PlannedSettingsPage label={activeSettingsSection ? settingsSectionDisplayLabel(activeSettingsSection, locale, webT) : webT("nav.settings")} />} />
    );
  } else {
    screen = (
      <>
        <P.Frame top={botTopBar} rail={rail} sidebar={sidebar} main={mainArea} />
        {newBot && <NewBotDialog onClose={() => setNewBot(false)} onCreated={(botId) => { setNewBot(false); setUi({ mode: "bots", botId, panelThreadId: null }); }}
          initial={scene === "2PU-1" ? { name: "Reviewer", purpose: "Reviews every PR before merge and asks me when unsure.", face: { shape: "squircle", color: "goat", goat: true } } : undefined} />}
      </>
    );
  }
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
      {screen}
      {commandPalette}
      <V1Boundary style={{ display: "contents", ["--workspace-topbar-height" as string]: "28px" }}>
        {sharedSidebarWidth.probe}
      </V1Boundary>
    </div>
  );
}

function Disconnected() {
  const webT = useWebT();
  const connection = useHostSelector((s) => s.connection, Object.is);
  return (
    <div style={{ flex: 1, display: "flex", alignItems: "center", justifyContent: "center", color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 13 }}>
      {connection === "open" ? webT("app.loadingBots") : webT("app.disconnectedBots")}
    </div>
  );
}

// ---------------------------------------------------------------- sidebar

function BotSidebar({ rows, ui, setUi, onNewBot, onOpenPalette, onSelectBot }: { rows: BotRowData[]; ui: ReturnType<typeof useUi>[0]; setUi: ReturnType<typeof useUi>[1]; onNewBot: () => void; onOpenPalette: () => void; onSelectBot?: () => void }) {
  const webT = useWebT();
  const pinned = ui.pinned.map((id) => rows.find((r) => r.botId === id)).filter((r): r is BotRowData => !!r);
  const rest = sortBots(rows.filter((r) => !ui.pinned.includes(r.botId)));
  const needs = rest.filter((r) => r.state === "needs-you");
  const others = rest.filter((r) => r.state !== "needs-you");
  const [needsOpen, setNeedsOpen] = useState(true);
  const [dragging, setDragging] = useState<string | null>(null);
  const { now } = useHostContext();
  const select = (id: string) => { setUi({ mode: "bots", botId: id, panelThreadId: null }); onSelectBot?.(); };
  // The 'Now' strip (owner 2026-11-30): what needs the person, then what runs, across every machine.
  const cards = useHostSelector((s) => s.state.cards, Object.is);
  const providerEntries = useProviderEntries();
  const now3 = useMemo(() => nowItems(cards), [cards]);
  const openNow = (card: ThreadCard) => {
    if (card.kind === "bot" && card.botId) select(card.botId);
    else setUi({ mode: "threads", threadId: card.id });
  };
  const drag = (id: string): P.El => ({
    draggable: true,
    onDragStart: (e) => { e.dataTransfer.setData("text/x-goat2-bot", id); e.dataTransfer.effectAllowed = "move"; setDragging(id); },
    onDragEnd: () => setDragging(null),
  } as P.El);
  const dropOnTiles = (index?: number): P.El => ({
    onDragOver: (e) => { if (e.dataTransfer.types.includes("text/x-goat2-bot")) e.preventDefault(); },
    onDrop: (e) => {
      const id = e.dataTransfer.getData("text/x-goat2-bot");
      if (!id) return;
      e.preventDefault(); e.stopPropagation();
      setUi((s) => { const rest = s.pinned.filter((x) => x !== id); const at = index === undefined ? rest.length : Math.min(index, rest.length); return { pinned: [...rest.slice(0, at), id, ...rest.slice(at)] }; });
      setDragging(null);
    },
  });
  const dropOnList: P.El = {
    onDragOver: (e) => { if (dragging && ui.pinned.includes(dragging)) e.preventDefault(); },
    onDrop: (e) => { const id = e.dataTransfer.getData("text/x-goat2-bot"); if (id && ui.pinned.includes(id)) { e.preventDefault(); setUi((s) => ({ pinned: s.pinned.filter((x) => x !== id) })); } setDragging(null); },
  };
  const row = (r: BotRowData) => {
    const selected = ui.mode === "bots" && ui.botId === r.botId;
    const root = { ...btn(r.name, () => select(r.botId), { "data-selected": selected, "data-bot-row": r.botId }), ...drag(r.botId) };
    const face = <Face bot={r} size={32} />;
    if (r.state === "needs-you") {
      return selected
        ? <P.BotRowNeedsSelected key={r.botId} face={face} dot={<P.RowDotSelected />} name={r.name} line={r.line} root={root} />
        : <P.BotRowNeeds key={r.botId} face={face} dot={<P.RowDot />} name={r.name} line={r.line} root={root} />;
    }
    return <P.BotRow key={r.botId} face={face} name={r.name} line={r.line} time={shortTime(r.updatedAt, now())} root={root} />;
  };
  const showTiles = pinned.length > 0 || dragging !== null;
  return (
    <P.Sidebar>
      <P.SidebarSearch search={btn(webT("nav.searchCommands"), onOpenPalette, { title: webT("nav.searchCommands"), "data-command-palette-trigger": "" })} compose={btn(webT("nav.newBot"), onNewBot, { title: webT("nav.newBot") })} />
      <NowStrip items={now3} providers={providerEntries} onOpen={openNow} />
      {showTiles && (pinned.length > 0 ? (
        <P.PinnedGrid root={{ ...dropOnTiles(), "data-pinned-grid": "" }}>
          {pinned.map((r, i) => (
            <P.PinnedTile key={r.botId} face={<Face bot={r} size={32} />} dot={r.state === "needs-you" ? <P.TileDot /> : null} name={r.name}
              root={{ ...btn(r.name, () => select(r.botId), { "data-selected": ui.mode === "bots" && ui.botId === r.botId, "data-tile": r.botId,
                onContextMenu: (e) => { e.preventDefault(); setUi((s) => ({ pinned: s.pinned.filter((x) => x !== r.botId) })); } }), ...drag(r.botId), ...dropOnTiles(i) }} />
          ))}
        </P.PinnedGrid>
      ) : (
        <div {...(dropOnTiles() as object)} data-pin-slot="" style={{ margin: "2px 0 8px", height: 44, borderRadius: 12, background: "var(--goat2-input-bg, #EDEDED)", color: "var(--goat2-faint, #8F8F8F)", display: "flex", alignItems: "center", justifyContent: "center", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12 }}>{webT("nav.dragHereToPin")}</div>
      ))}
      <div {...(dropOnList as object)} style={{ display: "flex", flexDirection: "column", minHeight: 0, overflow: "auto", flex: 1 }}>
        {needs.length > 0 && <P.SectionHeaderCount label={webT("nav.needsYou")} count={needs.length} root={btn(needsOpen ? webT("nav.collapseNeedsYou") : webT("nav.expandNeedsYou"), () => setNeedsOpen((v) => !v), { "aria-expanded": needsOpen })} />}
        {needsOpen && needs.map(row)}
        {others.length > 0 && <P.SectionHeader label={webT("nav.bots")} />}
        {others.map(row)}
      </div>
    </P.Sidebar>
  );
}

// ---------------------------------------------------------------- chat

/** Settings > GOAT Bot: the bot's model (board 1QYE-2), wired through update_bot across any enabled provider. */
function BotSettingsPage({ bot }: { bot: BotRowData | null }) {
  const webT = useWebT();
  const profileSelection = useHostSelector((s) => (bot ? s.state.bots[bot.botId]?.defaultModelSelection : undefined), Object.is);
  const { change, error, selection, applying } = useBotModelChange(
    bot?.botId ?? null,
    bot?.threadId ?? null,
    bot?.card?.engine.modelSelection ?? profileSelection,
  );
  if (!bot) return <div style={{ padding: 32, color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 13 }}>{webT("app.loadingBots")}</div>;
  return <BotSettingsMain name={bot.name} purpose={bot.purpose || null} selection={selection ?? DEFAULT_SELECTION} onChange={change} error={error} applying={applying} />;
}

function BotModelPicker({ bot, running, openRequestNonce }: { bot: BotRowData; running: boolean; openRequestNonce?: number }) {
  const client = useClient();
  const profileSelection = useHostSelector((s) => s.state.bots[bot.botId]?.defaultModelSelection, Object.is);
  const { change, error, selection, applying } = useBotModelChange(
    bot.botId,
    bot.threadId,
    bot.card?.engine.modelSelection ?? profileSelection,
  );
  const handleSwitchNow = change === null ? null : (next: Selection) => {
    if (bot.threadId && running) {
      void client.command({ type: "stop_thread", threadId: bot.threadId }).finally(() => {
        change(next);
      });
      return;
    }
    change(next);
  };
  return (
    <ModelChip
      selection={selection ?? DEFAULT_SELECTION}
      onChange={change}
      onSwitchNow={handleSwitchNow}
      label={bot.name}
      error={error}
      applying={applying}
      switchingStopsTurn={running}
      scopeKey={bot.threadId ?? bot.botId}
      locked={null}
      {...(openRequestNonce !== undefined ? { openRequestNonce } : {})}
    />
  );
}

const BOT_NO_STREAMING: Readonly<Record<string, string>> = {};
const BOT_NO_RUNNING: Readonly<Record<string, TurnItem>> = {};

export function BotChat({ bot, onOpenTask, onOpenComputerUseSettings, onShowTurnDiff }: { bot: BotRowData; onOpenTask: (id: string) => void; onOpenComputerUseSettings?: () => void; onShowTurnDiff?: () => void }) {
  const client = useClient();
  const providerEntries = useProviderEntries();
  const snap = useHostSelector((s) => ({
    outbox: s.outbox,
    connection: s.connection,
    everConnected: s.everConnected,
    disconnectCount: s.disconnectCount,
    intentionallyClosed: s.intentionallyClosed,
    demo: s.demo,
  }));
  const thread = useThread(bot.threadId);
  const view = useThreadView(bot.threadId);
  const inputRef = useRef<V1ComposerEditorHandle | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  const [editingDraft, setEditingDraft] = useState("");
  const [queueOpen, setQueueOpen] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [modelPickerNonce, setModelPickerNonce] = useState(0);
  useEffect(() => subscribeModelPickerToggle(() => { setModelPickerNonce((n) => n + 1); return true; }), []);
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
  const composer = useV1ThreadComposerState({
    threadId: bot.threadId,
    draftKey: `bot:${bot.botId}`,
    timelinePrompts,
    editorRef: inputRef,
    suspended: editing !== null,
  });
  const draft = composer.draft;
  const setDraft = composer.setDraft;
  const outbox = useMemo(
    () => snap.outbox.filter((e) => e.target.botId === bot.botId || (bot.threadId !== null && e.target.threadId === bot.threadId)),
    [snap.outbox, bot.botId, bot.threadId],
  );
  const uploads = useComposerAttachmentUploads({ threadId: bot.threadId });
  // Needs-you dock (docs/structure/70): the bot's asks are answered in the composer's top drawer, not in the transcript.
  const dock = useComposerDock({
    threadId: bot.threadId,
    openRequests: thread.openRequests,
    requestItems: thread.requestItems,
    hasOlder: thread.hasOlder,
    draft,
    setDraft,
    suspended: editing !== null,
  });
  const modelSelection = bot.card?.engine.modelSelection ?? DEFAULT_SELECTION;
  const activeProviderDriver =
    providerEntries?.find((p) => p.instanceId === modelSelection.instanceId)?.driver ?? null;
  const triggers = useV1ComposerTriggers({
    cwd: bot.card?.engine.cwd ?? null,
    threadId: bot.threadId,
    providers: providerEntries,
    providerDriver: activeProviderDriver,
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
  const fenced = bot.card?.fenced !== undefined && bot.card?.fenced !== null;
  const running = !fenced && thread.activeRunId !== null;
  const queued = bot.threadId && !fenced ? thread.queued : [];
  const pending = useMemo(
    () => [
      ...(fenced ? [] : thread.starting).map((s) => ({ id: s.clientRequestId, text: s.text, createdAt: s.at })),
      ...outbox.map((o) => ({ id: o.clientRequestId, text: o.text, createdAt: o.createdAt })),
    ],
    [outbox, thread.starting, fenced],
  );
  const providerUsage = useProviderUsage(modelSelection);
  const contextUsage = view?.usage?.usage ?? bot.card?.contextUsage ?? null;
  const locale = useWebLocale();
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
  const runCommand = async (body: Parameters<typeof client.command>[0]) => {
    setError(null);
    const r = await client.command(body);
    if (!r.ok) setError(r.error?.message ?? "The host did not take this.");
    return r;
  };
  const send = async (options?: { readonly alternateModifier?: boolean }) => {
    if (fenced) return;
    if (editing && bot.threadId) {
      const rawText = (inputRef.current?.getValue() ?? editingDraft).trim();
      if (!rawText) return;
      const text = expandV1CapabilityChipsForSend(rawText);
      const r = await runCommand({ type: "edit_queued", threadId: bot.threadId, inputId: editing, text });
      if (r.ok) { setEditing(null); setEditingDraft(""); }
      return;
    }
    const snapshot = composer.snapshotForSend();
    // A question in the dock: Enter answers it (Next question / Submit).
    if (dock.active === "question") { await dock.beforeSend(snapshot.text); return; }
    if (uploads.pending || uploads.hasFailed) return;
    const expanded = composer.buildSubmitPayload(snapshot.text).trim();
    const sentAttachments = uploads.attachments;
    const outgoingText = appendSnapShotContextToMessage(expanded, uploads.items);
    // While a model change is pending the message stays in the composer (sending would race the change); an open
    // approval is declined only when the message really goes out.
    if ((!outgoingText && sentAttachments.length === 0) || modelChangePending(bot.threadId)) return;
    if (!(await dock.beforeSend(outgoingText))) return;
    if (modelChangePending(bot.threadId)) return;
    client.sendMessage(
      bot.threadId ? { threadId: bot.threadId, botId: bot.botId } : { botId: bot.botId },
      outgoingText,
      followUpModeOf(bot.card, {
        followUpBehavior,
        running,
        alternateModifier: options?.alternateModifier,
      }),
      sentAttachments.length > 0 ? sentAttachments : undefined,
    );
    // Text typed while the approval was being declined stays.
    if (expanded) composer.recordSent(expanded);
    composer.clearAfterSend(snapshot.text, snapshot.largePastes);
    if (sentAttachments.length > 0) uploads.clearSent(sentAttachments.map((a) => a.id));
  };

  // Fallback Paper transcript only when the bot has no thread/view yet (e.g. cold offline before first bot thread).
  const fallbackTranscript = () => {
    const items: ReactNode[] = [];
    for (const e of thread.entries) {
      if (e.kind === "user" && e.source === "system") items.push(<P.RoutineLine key={e.key} text={`${e.text} · ${clock(e.at)}`} />);
      else if (e.kind === "user") items.push(<UserBubble key={e.key} text={e.text} />);
      else if (e.kind === "bot") items.push(<P.BotMessage key={e.key} text={<V1BotMarkdown text={e.text} streaming={e.streaming} streamingId={e.key.replace(/^stream-/, "")} />} />);
      else if (e.kind === "child") {
        const worked = e.reported ? ` · worked for ${duration(e.at, e.reported.at)}` : " · working";
        items.push(<P.ChildRow key={e.key} text={`${e.task}${worked}`} root={btn(e.task, () => onOpenTask(e.childThreadId), { "data-child-row": e.childThreadId })} />);
      } else if (e.kind === "ask") {
        items.push(<P.AskedLine key={e.key} text={"Asked: " + e.summary} state={"· " + (e.answer ?? "waiting")} />);
      }
    }
    for (const o of outbox) {
      const status = o.status === "unconfirmed" ? "Not confirmed" : o.status === "failed" ? `Not sent · ${o.error ?? ""}` : snap.connection === "open" ? "Sent" : `Sent · ${bot.name} starts when the host connects`;
      const label = o.text || (o.attachments?.map((a) => a.name).join(", ") ?? "");
      items.push(
        <P.SentMessage key={o.clientRequestId} text={label} status={status}
          face={o.status === "unconfirmed" || o.status === "failed" ? null : <Face bot={bot} size={12} live reading />}
          actions={o.status === "unconfirmed" || o.status === "failed" ? <>
            <TextButton label="Resend" onClick={() => client.resend(o.clientRequestId)} />
            <TextButton label="Delete" onClick={() => client.discard(o.clientRequestId)} />
          </> : null} />,
      );
    }
    return <P.Transcript root={{ "data-transcript": "" }}>{items}</P.Transcript>;
  };

  // Worker threads are listed in the right panel (Tasks), not in the chat (owner 2026-11-30).
  const timelineFooter =
    outbox.length > 0 ? (
      <div className="mx-auto flex w-full max-w-[43.75rem] flex-col gap-1.5 px-6 pb-3">
        {outbox.map((o) => {
          const status = o.status === "unconfirmed" ? "Not confirmed" : o.status === "failed" ? `Not sent · ${o.error ?? ""}` : snap.connection === "open" ? "Sent" : `Sent · ${bot.name} starts when the host connects`;
          const label = o.text || (o.attachments?.map((a) => a.name).join(", ") ?? "");
          return (
            <div key={o.clientRequestId} data-outbox={o.status} className="flex min-w-0 justify-end gap-2 text-muted-foreground text-xs">
              <span className="min-w-8 max-w-60 shrink truncate" title={label}>{label}</span>
              <span className="min-w-0 truncate" title={status}>{status}</span>
              {(o.status === "unconfirmed" || o.status === "failed") && <>
                <button type="button" className="shrink-0 whitespace-nowrap underline" onClick={() => client.resend(o.clientRequestId)}>Resend</button>
                <button type="button" className="shrink-0 whitespace-nowrap underline" onClick={() => client.discard(o.clientRequestId)}>Delete</button>
              </>}
            </div>
          );
        })}
      </div>
    ) : null;

  const botThreadId = bot.threadId;
  const transcript =
    botThreadId && view ? (
      // Scoped strictly to the transcript lane: Paper bot-home shell (header, sidebar, composer) stays outside [data-v1].
      <V1Boundary
        data-bot-timeline={botThreadId}
        data-transcript=""
        style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, minWidth: 0, width: "100%" }}
      >
        <V1ThreadTimeline
          threadId={botThreadId}
          variant="bot"
          onShowTurnDiff={onShowTurnDiff}
          lines={view.lines}
          streaming={fenced ? BOT_NO_STREAMING : view.streaming}
          streamKinds={view.streamKinds}
          running={fenced ? BOT_NO_RUNNING : view.running}
          stopped={fenced}
          cwd={bot.card?.engine.cwd}
          onOpenThread={onOpenTask}
          awaitingUser={dock.active === "approval" ? "approval" : dock.active === "question" ? "input" : null}
          history={{ hasOlder: thread.hasOlder, loading: view.pageReqId !== null, error: view.pageError ?? null, onLoadOlder: () => client.readOlder(botThreadId) }}
          pending={pending}
          starting={!fenced && thread.starting.length > 0}
          footer={timelineFooter}
          rowsFilter={botChatRows}
        />
      </V1Boundary>
    ) : (
      fallbackTranscript()
    );

  const queueBanner = queued.length > 0 && bot.threadId ? (
    <div style={{ boxSizing: "border-box", maxWidth: 700, paddingInline: 24, width: "100%" }}>
      <P.QueueBanner
        count={queued.length}
        header={btn(queueOpen ? "Collapse queued messages" : "Expand queued messages", () => setQueueOpen((v) => !v), { "aria-expanded": queueOpen })}
        rows={queueOpen ? <QueuedMessages key={bot.threadId} queued={queued} threadId={bot.threadId} running={running} run={runCommand}
          displayText={collapseV1CapabilityContextForDraft}
          edit={(q) => { setEditing(q.inputId); setEditingDraft(collapseV1CapabilityContextForDraft(q.text)); }} /> : null}
      />
    </div>
  ) : null;

  const activeDraft = editing !== null ? editingDraft : draft;
  const canSend = (editing !== null ? editingDraft.trim() !== "" : (composer.hasContent || uploads.attachments.length > 0) && !uploads.pending && !uploads.hasFailed) && !fenced;
  const macPlatform = typeof navigator !== "undefined" && /mac|iphone|ipad|ipod/i.test(navigator.platform);
  const sendLabels = followUpSendButtonLabels({
    editing: editing !== null,
    running,
    card: bot.card,
    followUpBehavior,
    macPlatform,
  });
  const sendBtn = (
    <div
      {...(btn(
        sendLabels.ariaLabel,
        () => void send(),
        {
          "aria-disabled": !canSend,
          "data-send": "",
          ...(sendLabels.title ? { title: sendLabels.title } : {}),
          onClick: (e) => void send({ alternateModifier: e.metaKey || e.ctrlKey }),
          onKeyDown: (e) => {
            if (isImeComposingEvent(e)) return;
            if (e.key === "Enter" || e.key === " ") {
              e.preventDefault();
              void send({ alternateModifier: e.metaKey || e.ctrlKey });
            }
          },
        },
      ) as object)}
      style={{
        alignItems: "center",
        backgroundColor: canSend ? "var(--goat2-ink, #0D0D0D)" : "var(--goat2-primary-disabled, #0D0D0D33)",
        borderRadius: 9999,
        display: "flex",
        flexShrink: 0,
        height: 28,
        justifyContent: "center",
        width: 28,
      }}
    >
      <svg width="16" height="16" viewBox="0 0 24 24"><path d="M12 19V5M5 12l7-7 7 7" fill="none" stroke="var(--goat2-primary-ink, #FFFFFF)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" /></svg>
    </div>
  );
  const canDropThreadContext = editing === null && dock.active !== "question" && !dock.inputDisabled;
  const handleDropThreadContext = (refs: ReadonlyArray<V1DroppedThreadContextRef>) => {
    const cards = client.getSnapshot().state.cards;
    const chips = refs
      .filter((ref) => ref.threadId.trim().length > 0 && ref.threadId !== bot.threadId)
      .map((ref) => {
        const title = ref.title?.trim() || cards[ref.threadId]?.title || ref.threadId;
        return createV1ThreadChipInsertion(ref.threadId, title);
      });
    if (chips.length > 0) inputRef.current?.insertChips(chips);
  };
  const stopAndSend =
    running && bot.threadId ? (
      <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
        {(composer.hasContent || editing !== null || uploads.attachments.length > 0) && sendBtn}
        <P.ComposerStop
          button={btn("Stop", () => bot.threadId && void runCommand({ type: "stop_thread", threadId: bot.threadId }), { "data-bot-stop": "" })}
        />
      </div>
    ) : (
      sendBtn
    );

  return (
    <P.ChatColumn
      transcript={transcript}
      composer={<div style={{ alignItems: "center", backgroundColor: "var(--goat2-canvas, #FFFFFF)", color: "var(--goat2-ink, #0D0D0D)", containerType: "inline-size", display: "flex", flexDirection: "column", minWidth: 0, width: "100%" }}>
        <StatusBanners items={statusBanners} maxWidth={700} paddingInline={24} workspace={bot.card?.workspace?.worktreePath ? <WorkspaceRestoreBanner key={bot.card.id} threadId={bot.card.id} worktreePath={bot.card.workspace.worktreePath} runKey={`${thread.activeRunId ?? ""}:${bot.card.status}`} /> : null} />
        {dock.error && <div role="alert" style={{ color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, padding: "0 24px 6px", maxWidth: 700, width: "100%", boxSizing: "border-box" }}>{dock.error}</div>}
        {(error || editing) && (
          <div role={error ? "alert" : undefined} style={{ color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, padding: "0 24px 6px", maxWidth: 700, width: "100%", boxSizing: "border-box" }}>
            {error ?? <>Editing a queued message · <span {...(btn("Cancel editing", () => { setEditing(null); setEditingDraft(""); }) as object)} style={{ textDecoration: "underline" }}>Cancel</span></>}
          </div>
        )}
        {queueBanner}
        <V1ThreadComposer
          variant="bot"
          drawer={dock.drawer}
          triggerMenu={<V1ComposerTriggerMenu open={triggers.open} triggerKind={triggers.trigger?.kind ?? null} items={triggers.items} highlightedIndex={triggers.highlightedIndex} isLoading={triggers.isLoading} emptyMessage={triggers.emptyMessage} errorText={triggers.errorText} onHighlightIndex={triggers.setHighlightedIndex} onSelect={triggers.selectItem} onDismiss={triggers.dismiss} />}
          stashBadge={!editing && dock.active !== "question" && composer.stashEntries.length > 0 ? <V1ComposerStashBadge count={composer.stashEntries.length} menuOpen={composer.stashMenuOpen} onToggleMenu={() => composer.setStashMenuOpen((open) => !open)} /> : null}
          stashMenu={!editing && dock.active !== "question" && composer.stashMenuOpen ? <V1ComposerStashMenu entries={composer.stashEntries} shortcutLabel={composer.stashShortcutLabel} onRestore={composer.restoreStashEntry} onDelete={composer.deleteStashEntry} onClose={() => composer.setStashMenuOpen(false)} /> : null}
          input={
            <V1ComposerEditor
              ref={inputRef}
              value={activeDraft}
              placeholder={dock.placeholder ?? `Message ${bot.name}`}
              ariaLabel={`Message ${bot.name}`}
              disabled={dock.inputDisabled}
              isRunning={running && editing === null && dock.active !== "question"}
              largePastes={editing !== null ? [] : composer.largePastes}
              onChange={editing !== null ? setEditingDraft : dock.onInput}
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
          picker={<div style={{ display: "flex", alignItems: "center", gap: 4, minWidth: 0, flexShrink: 1 }}>{bot.threadId ? <ContextUsageRing usage={contextUsage} modelName={modelSelection.model} /> : null}<BotModelPicker bot={bot} running={running || (!fenced && bot.card?.status === "running")} openRequestNonce={modelPickerNonce} /></div>}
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

function Overview({ bot, scene, onOpenTask, onOpenMemory, onEdit }: { bot: BotRowData; scene: string | null; onOpenTask: (id: string) => void; onOpenMemory: () => void; onEdit: () => void }) {
  const hostState = useHostSelector((s) => s.state, (a, b) => a.cards === b.cards);
  const { now } = useHostContext();
  const parent = useThread(bot.threadId);
  const workers = bot.threadId ? workerThreads(hostState, bot.threadId) : [];
  const childTimes = new Map<string, string>();
  for (const e of parent.entries) if (e.kind === "child" && e.reported) childTimes.set(e.childThreadId, duration(e.at, e.reported.at));
  return (
    <P.Panel>
      <P.PanelHeader face={<Face bot={bot} size={44} live />} name={bot.name} purpose={bot.purpose} edit={btn(`${bot.name} settings`, onEdit, { title: `${bot.name} settings` })} editIcon={<P.PanelEditIcon />} />
      <P.PanelTabs home={{ "aria-selected": true, role: "tab" }} library={btn(webTForLocale("nav.memory"), onOpenMemory)} />
      {scene === "U8-1" && <P.AsleepCard wake={plannedProps("machines")} other={plannedProps("machines")} />}
      <BotOverviewTasks key={bot.botId} tasks={workers} childTimes={childTimes} now={now()} onOpenTask={onOpenTask} />
    </P.Panel>
  );
}

/** The face gallery's faces (board 2D0-1): v1's face engine in a given state. */
function GalleryFace({ face, size, state }: { face: Parameters<RenderFace>[0]; size: number; state: Parameters<RenderFace>[2] }) {
  return <V1BotFaceAt shape={face.shape} color={face.color} main={face.main} size={size} place="list" state={state} />;
}
