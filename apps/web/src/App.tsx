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
import { Planned, plannedProps } from "./planned/Planned.tsx";
import { plannedTooltip } from "./planned/registry.ts";
import { useUi, type UiStore } from "./ui-state/uiState.ts";
import { bindUiHistory } from "./ui-state/history.ts";
import { readDomShortcutContext, resolveDailyShortcut, visibleSidebarThreadIds } from "./ui-state/shortcuts.ts";
import { resolveV1Navigation } from "./ui-state/v1Navigation.ts";
import { useReadBaselines } from "./threads/useReadBaselines.ts";
import { clock, duration, shortTime } from "./lib/format.ts";
import { botChatRows } from "./bot-home/botChatRows.ts";
import { Face } from "./bot-home/Face.tsx";
import { NowStrip } from "./bot-home/NowStrip.tsx";
import { nowItems } from "./bot-home/nowItems.ts";
import { cardNeedsYouCount } from "./requests/needsYouCount.ts";
import { FaceGallery, type RenderFace } from "@goat2/bot-face";
import { NewBotDialog } from "./bot-home/NewBot.tsx";
import { ThreadMode } from "./threads/ThreadMode.tsx";
import { WorkerPanel } from "./bot-home/WorkerPanel.tsx";
import { SETTINGS_ARCHIVED_PATH, SETTINGS_GENERAL_PATH, SETTINGS_GOAT_BOT_PATH, SETTINGS_INTEGRATIONS_PATH, SETTINGS_PROVIDERS_PATH, SETTINGS_PROJECTS_PATH } from "./settings/SettingsMode.tsx";
import { ProjectsSettingsMain } from "./settings/ProjectsSettingsPage.tsx";
import { SETTINGS_GROUPS, SettingsNav, settingsSection } from "./settings/SettingsNav.tsx";
import { PlannedSettingsPage } from "./settings/PlannedSettingsPage.tsx";
import { AppearanceSettingsMain, SETTINGS_APPEARANCE_PATH } from "./settings/AppearanceSettingsPage.tsx";
import { DeveloperSettingsMain, SETTINGS_DEVELOPER_PATH } from "./settings/DeveloperSettingsPage.tsx";
import { NotificationsSettingsMain, SETTINGS_NOTIFICATIONS_PATH } from "./settings/NotificationsPage.tsx";
import { SETTINGS_KEYBINDINGS_PATH, ShortcutsSettingsMain } from "./settings/ShortcutsSettingsPage.tsx";
import { AboutSettingsMain, SETTINGS_ABOUT_PATH } from "./settings/AboutSettingsPage.tsx";
import { ThreadNotifications } from "./notifications/ThreadNotifications.tsx";
import { closeThreadRightPanelTab, GeneralSettingsScreen, Goat2BrowserHost, installProviderPort, isConfirmDialogActive, isDefaultKeybindingCommand, openCommandPalette, RailAccountMenu, resolveHostThreadSearcher, resolveKeybindingCommand, setV1Location, setV1Navigator, SkillsMcpSettingsScreen, toggleThreadDiffPanel, toggleThreadRightPanel, usePublishHostProjects, useV1ComposerTriggers, useV1InboxSummary, useV1ThreadComposerState, V1AppRootOverlay, V1Boundary, V1BotFaceAt, V1BotMarkdown, V1CommandPalette, V1ComposerEditor, V1ComposerStashBadge, V1ComposerStashMenu, V1ComposerTriggerMenu, V1InboxScreen, V1ThreadComposer, V1ThreadTimeline, type V1ComposerEditorHandle } from "@v1/surfaces";
import { ContextUsageRing } from "./threads/ContextUsageRing.tsx";
import { deriveStatusBanners, StatusBanners } from "./threads/StatusBanners.tsx";
import { useProviderUsage } from "./agents/useProviderUsage.ts";
import { FleetMode } from "./fleet/FleetMode.tsx";
import { MachinesSettingsMain, SETTINGS_MACHINES_PATH } from "./settings/MachinesSettingsPage.tsx";
import { ArchivedThreadsMain } from "./settings/ArchivedThreadsPage.tsx";
import { InboxBridge } from "./inbox/InboxBridge.tsx";
import { DEFAULT_SELECTION, ModelChip, modelChangePending, useThreadModelChange } from "./providers/ModelChip.tsx";
import { hostProviderPort, type HostProviderPort } from "./providers/hostProviderPort.ts";
import { ProvidersProvider, useProviderEntries } from "./providers/context.tsx";
import { ProvidersMode } from "./providers/ProvidersMode.tsx";
import { setProvidersOpener } from "./providers/navigation.ts";
import { BotSettingsMain } from "./providers/BotSettings.tsx";
import { useProviderLock } from "./providers/lock.ts";
import { followUpModeOf } from "./host/followUpMode.ts";
import { useDesktopBridges } from "./desktop/useDesktopBridges.ts";
import { startTrayMenuFeed } from "./desktop/trayMenuFeed.ts";

/** Live resolved keybinding lookup for daily shell shortcuts (W6-W4). */
const liveShortcutLookup = {
  resolveCommand: resolveKeybindingCommand,
  isDefaultCommandBinding: isDefaultKeybindingCommand,
} as const;

const btn = (label: string, onClick: () => void, extra: P.El = {}): P.El => ({
  role: "button", tabIndex: 0, "aria-label": label, onClick, onKeyDown: (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); onClick(); } }, ...extra,
});

function sortBots(rows: BotRowData[]) {
  const rank = (r: BotRowData) => (r.role === "main" ? 0 : r.state === "working" ? 1 : 2);
  return rows.map((r, i) => ({ r, i })).sort((a, b) => rank(a.r) - rank(b.r) || a.i - b.i).map((x) => x.r);
}

/** A rail bot's badge: the open items waiting on the person in its session thread (structure/71 §5, per request). */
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
    setPort(p);
    return () => { installProviderPort(null); setPort(null); p.dispose(); };
  }, [client]);
  return <ProvidersProvider port={port}>{children}</ProvidersProvider>;
}

function Workspace({ ui: store, scene }: { ui: UiStore; scene: string | null }) {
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
  const [newBot, setNewBot] = useState(scene === "2PU-1");
  const openPalette = useCallback(() => openCommandPalette(), []);

  const toggleSidebar = useCallback(() => setUi((s) => ({ sidebarOpen: !s.sidebarOpen })), [setUi]);
  const shortcutStateRef = useRef({ ui, rows, main, bot, cards: hostState.cards, projects });
  shortcutStateRef.current = { ui, rows, main, bot, cards: hostState.cards, projects };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const cur = shortcutStateRef.current;
      const activeThreadId =
        cur.ui.mode === "threads"
          ? cur.ui.threadId
          : cur.ui.mode === "bots"
            ? (cur.bot?.threadId ?? null)
            : null;
      const activeCard = activeThreadId ? cur.cards[activeThreadId] ?? null : null;
      const canStopTurn = activeCard !== null && activeCard.status === "running" && activeCard.fenced == null;
      const ctx = readDomShortcutContext(e, {
        confirmDialogActive: isConfirmDialogActive(),
        canStopTurn,
      });
      const action = resolveDailyShortcut(e, ctx, liveShortcutLookup);
      if (!action) return;
      switch (action.type) {
        case "open_command_palette":
          // Lifted GOAT 1 CommandPalette owns Cmd+K/Ctrl+K directly; V1CommandPalette's capture-phase guard blocks it over ConfirmDialog.
          return;
        case "toggle_sidebar":
          e.preventDefault();
          toggleSidebar();
          return;
        case "new_thread":
          e.preventDefault();
          setUi({ mode: "threads", threadId: null });
          return;
        case "toggle_right_panel":
          e.preventDefault();
          if (cur.ui.mode === "threads") toggleThreadRightPanel(cur.ui.threadId);
          else setUi((s) => ({ panelOpen: !s.panelOpen }));
          return;
        case "toggle_diff":
          if (cur.ui.mode !== "threads") return;
          e.preventDefault();
          toggleThreadDiffPanel(cur.ui.threadId);
          return;
        case "close_active": {
          if (cur.ui.mode === "threads") {
            if (closeThreadRightPanelTab(cur.ui.threadId)) e.preventDefault();
            return;
          }
          if (cur.ui.mode === "bots" && cur.ui.panelOpen) {
            e.preventDefault();
            if (cur.ui.panelThreadId) setUi({ panelThreadId: null });
            else setUi({ panelOpen: false });
          }
          return;
        }
        case "stop_turn":
          if (!activeThreadId || !canStopTurn) return;
          e.preventDefault();
          void client.command({ type: "stop_thread", threadId: activeThreadId });
          return;
        case "jump_slot": {
          // In Threads mode with visible thread rows, Cmd+1..9 jumps to the Nth thread (v1 THREAD_JUMP_KEYBINDING_COMMANDS).
          if (cur.ui.mode === "threads") {
            const visibleIds = visibleSidebarThreadIds(document);
            const targetId = visibleIds[action.index];
            if (targetId) {
              e.preventDefault();
              setUi({ mode: "threads", threadId: targetId });
              return;
            }
          }
          // Otherwise switch visible rail slots: main bot, extra rail bots, Threads, Inbox, Fleet.
          const slots: Array<() => void> = [];
          if (cur.main) {
            const mainId = cur.main.botId;
            slots.push(() => setUi({ mode: "bots", botId: mainId, panelThreadId: null }));
          }
          for (const id of cur.ui.railBots) {
            const entry = cur.rows.find((r) => r.botId === id);
            if (entry && entry.role !== "main") {
              slots.push(() => setUi({ mode: "bots", botId: entry.botId, panelThreadId: null }));
            }
          }
          slots.push(() => setUi({ mode: "threads" }));
          slots.push(() => setUi({ mode: "inbox" }));
          slots.push(() => setUi({ mode: "fleet" }));
          const pick = slots[action.index];
          if (pick) {
            e.preventDefault();
            pick();
          }
          return;
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [client, setUi, toggleSidebar]);

  const lights = desktop ? <div data-no-drag="" style={{ width: 52, height: 12, flexShrink: 0 }} /> : <P.TrafficLights />;
  const navProps = {
    toggle: btn("Toggle main sidebar (⌘B)", toggleSidebar, { title: "Toggle main sidebar (⌘B)" }),
    back: btn("Back", () => history.back()),
    forward: btn("Forward", () => history.forward()),
  };
  const topLeft = ui.sidebarOpen
    ? <P.TopLeft lights={lights} nav={<P.NavButtons {...navProps} />} bell={<P.Bell button={plannedProps("notifications")} count={null} />} />
    : <P.TopLeftCollapsed lights={lights} nav={<P.NavButtonsCollapsed {...navProps} />} />;
  const stamp = build ? (
    <span data-build-stamp="" title={`${build.branch} · built ${build.builtAt}`} style={{ color: "var(--goat2-faint, #8F8F8F)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 11, lineHeight: "16px", marginRight: 8, whiteSpace: "nowrap" }}>
      {build.commit.slice(0, 7)}{build.dirty ? "+" : ""} · {build.branch}
    </span>
  ) : demo ? (
    <span data-demo-tag="" title="No GOAT host is connected: this prototype runs a demo host in the page." style={{ color: "var(--goat2-faint, #8F8F8F)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 11, lineHeight: "16px", marginRight: 8, padding: "0 6px", borderRadius: 4, background: "var(--goat2-surface-muted, #F3F3F3)" }}>{import.meta.env.VITE_GOAT2_COMMIT ? `Demo · ${import.meta.env.VITE_GOAT2_COMMIT}` : "Demo"}</span>
  ) : null;
  const topRight = (
    <P.TopRight>
      {ui.mode === "settings"
        ? (main ? <P.TopTitle face={<Face bot={main} size={20} live />} name={`Settings › ${settingsSection(ui.settingsPath ?? SETTINGS_PROVIDERS_PATH)?.label ?? "Providers"}`} button={{}} /> : <span />)
        : bot ? <P.TopTitle face={<Face bot={bot} size={20} live />} name={bot.name} button={{}} /> : <span />}
      <P.TopActions split={plannedProps("multiplexer")} share={plannedProps("share")} stamp={stamp}
        panel={btn("Toggle right panel", () => setUi((s) => ({ panelOpen: !s.panelOpen })), { "aria-pressed": ui.panelOpen, "data-active": ui.panelOpen })} />
    </P.TopRight>
  );

  const railExtra = ui.railBots.map((id) => rows.find((r) => r.botId === id)).filter((r): r is BotRowData => !!r && r.role !== "main").map((r) => (
    <P.RailMainBot key={r.botId} face={<Face bot={r} size={17} place="rail" />} badge={railCount(r) > 0 ? <P.RailBadge count={railCount(r)} /> : null}
      button={btn(r.name, () => setUi({ mode: "bots", botId: r.botId, panelThreadId: null }), { "data-active": ui.mode === "bots" && ui.botId === r.botId, title: r.name })} />
  ));
  const rail = (
    <P.Rail
      main={main ? <P.RailMainBot face={<Face bot={main} size={17} place="rail" />} badge={needsCount > 0 ? <P.RailBadge count={needsCount} /> : null}
        button={btn(main.name, () => setUi({ mode: "bots", botId: main.botId, panelThreadId: null }), { "data-active": ui.mode === "bots" && ui.botId === main.botId, title: main.name })} /> : null}
      extra={railExtra}
      home={<P.RailHome button={btn("Threads", () => setUi({ mode: "threads" }), { "data-active": ui.mode === "threads", title: "Threads" })} />}
      more={<div style={{ position: "relative" }}>
        <P.RailMore button={btn("Add a bot to the rail", () => setRailSearch((v) => !v), { "data-active": railSearch, title: "Add a bot to the rail" })} />
        {railSearch && <RailSearchPopover rows={rows} railBots={ui.railBots} onAdd={(id) => setUi((s) => ({ railBots: s.railBots.includes(id) ? s.railBots : [...s.railBots, id] }))} onClose={() => setRailSearch(false)} />}
      </div>}
      nav={<>
        <P.RailActivity button={plannedProps("activity")} />
        <div style={{ position: "relative" }} data-rail-inbox="">
          <P.RailInbox button={btn(inbox.count > 0 ? `Inbox, ${inbox.count} waiting on you` : "Inbox", () => setUi({ mode: "inbox" }),
            { "data-active": ui.mode === "inbox", title: inbox.count > 0 ? `Inbox · ${inbox.count} waiting on you` : "Inbox", ...(ui.mode === "inbox" ? { "aria-current": "page" as const } : {}) })} />
          {inbox.count > 0 ? <P.RailBadge count={inbox.count} /> : null}
        </div>
        <P.RailUsage button={plannedProps("usage")} />
        <P.RailPulls button={plannedProps("pull-requests")} />
        <P.RailMemory button={plannedProps("library-memory")} />
        <P.RailRoutines button={plannedProps("routines")} />
        <P.RailMachines button={btn("Fleet", () => setUi({ mode: "fleet" }), { "data-active": ui.mode === "fleet", title: "Fleet", ...(ui.mode === "fleet" ? { "aria-current": "page" as const } : {}) })} />
      </>}
      bottom={<><P.RailSearch button={btn("Search & commands (⌘K)", () => openPalette(), { title: "Search & commands (⌘K)", "data-command-palette-trigger": "" })} /><RailAccountMenu sections={LIVE_SETTINGS_SECTIONS.filter((section) => section.path !== SETTINGS_PERMISSIONS_PATH || permissionsAvailable())} active={ui.mode === "settings"}
        build={build ? `${build.commit.slice(0, 7)}${build.dirty ? "+" : ""} · ${build.branch}` : demo ? "Demo" : null}
        onOpen={(path) => setUi({ mode: "settings", settingsPath: path, settingsSearch: {} })} /></>}
    />
  );

  const sidebar = ui.sidebarOpen ? <BotSidebar rows={rows} ui={ui} setUi={setUi} onNewBot={() => setNewBot(true)} onOpenPalette={() => openPalette()} /> : null;
  const mainArea = bot
    ? <P.Main chat={<BotChat key={bot.botId} bot={bot} onOpenTask={(id) => setUi({ panelThreadId: id, panelOpen: true })} />} panel={!ui.panelOpen ? null : ui.panelThreadId ? <WorkerPanel threadId={ui.panelThreadId} onBack={() => setUi({ panelThreadId: null })} onOpen={() => setUi((s) => ({ mode: "threads", threadId: s.panelThreadId, panelThreadId: null }))} /> : <Overview bot={bot} scene={scene} onOpenTask={(id) => setUi({ panelThreadId: id })} onEdit={() => setUi({ mode: "settings", settingsPath: SETTINGS_GOAT_BOT_PATH, settingsSearch: { botId: bot.botId } })} />} />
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
        return (r.ok ? r.value?.directoryBrowse : undefined) ?? { error: r.error ?? { message: "The host did not take this." } };
      }}
      openProjectFolder={async (workspaceRoot) => {
        const r = await client.command({ type: "open_project_folder", workspaceRoot });
        const opened = r.ok ? r.value?.projectOpened : undefined;
        return opened ?? { error: r.error?.message ?? "The host did not take this." };
      }}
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
          setUi((s) => ({ panelOpen: !s.panelOpen }));
        }
      }}
    />
  );

  let screen: ReactNode;
  if (ui.mode === "threads") {
    screen = <ThreadMode ui={ui} setUi={setUi} rail={rail} lights={desktop ? null : <P.ThreadTrafficLights />} stamp={stamp} toggleSidebar={toggleSidebar} />;
  } else if (ui.mode === "fleet") {
    screen = (
      <FleetMode ui={ui} setUi={setUi} rail={rail}
        top={<P.TopBar>{topLeft}<P.TopRight><span style={{ color: "var(--goat2-ink, #0D0D0D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 14, fontWeight: 600 }}>Fleet</span><span /></P.TopRight></P.TopBar>} />
    );
  } else if (ui.mode === "inbox") {
    const inboxTop = main ? <P.TopTitle face={<Face bot={main} size={20} live />} name="Inbox" button={{}} /> : <span />;
    screen = (
      <P.Frame top={<P.TopBar>{topLeft}<P.TopRight>{inboxTop}<span /></P.TopRight></P.TopBar>} rail={rail} sidebar={null}
        main={<V1Boundary data-inbox-main="" style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, height: "100%" }}>
          {/* An item opens where it is answered (structure/71, 70): a bot's own thread in bot home, any other in thread mode. */}
          <V1InboxScreen onOpenThread={(threadId) => {
            const bot = rows.find((r) => r.threadId === threadId);
            setUi(bot ? { mode: "bots", botId: bot.botId, panelThreadId: null } : { mode: "threads", threadId });
          }} />
        </V1Boundary>} />
    );
  } else if (ui.mode === "settings") {
    const top = <P.TopBar>{topLeft}{topRight}</P.TopBar>;
    const settingsNav = <SettingsNav path={ui.settingsPath ?? SETTINGS_PROVIDERS_PATH} onOpen={(path) => setUi({ settingsPath: path, settingsSearch: {} })} />;
    screen = (
      ui.settingsPath === SETTINGS_GOAT_BOT_PATH
        ? <P.Frame top={top} rail={rail} sidebar={ui.sidebarOpen ? settingsNav : null} main={<BotSettingsPage bot={settingsBot} />} />
        : ui.settingsPath === SETTINGS_GENERAL_PATH
        ? <P.Frame top={top} rail={rail} sidebar={ui.sidebarOpen ? settingsNav : null} main={
            <V1Boundary data-settings-page="general" style={{ backgroundColor: "var(--background)", display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0, overflow: "auto", paddingBlock: 28 }}>
              <GeneralSettingsScreen />
            </V1Boundary>} />
        : ui.settingsPath === SETTINGS_APPEARANCE_PATH
          ? <P.Frame top={top} rail={rail} sidebar={ui.sidebarOpen ? settingsNav : null} main={<AppearanceSettingsMain />} />
        : ui.settingsPath === SETTINGS_INTEGRATIONS_PATH
        ? <P.Frame top={top} rail={rail} sidebar={ui.sidebarOpen ? settingsNav : null} main={
            <V1Boundary data-settings-page="integrations" style={{ backgroundColor: "var(--background)", display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0, overflow: "auto", paddingBlock: 28 }}>
              <SkillsMcpSettingsScreen />
            </V1Boundary>} />
        : ui.settingsPath === SETTINGS_PERMISSIONS_PATH && permissionsAvailable()
          ? <P.Frame top={top} rail={rail} sidebar={ui.sidebarOpen ? settingsNav : null} main={<PermissionsSettingsMain />} />
        : ui.settingsPath === SETTINGS_NOTIFICATIONS_PATH
          ? <P.Frame top={top} rail={rail} sidebar={ui.sidebarOpen ? settingsNav : null} main={<NotificationsSettingsMain />} />
        : ui.settingsPath === SETTINGS_KEYBINDINGS_PATH
          ? <P.Frame top={top} rail={rail} sidebar={ui.sidebarOpen ? settingsNav : null} main={<ShortcutsSettingsMain hash={settingsHash} />} />
        : ui.settingsPath === SETTINGS_ABOUT_PATH
          ? <P.Frame top={top} rail={rail} sidebar={ui.sidebarOpen ? settingsNav : null} main={<AboutSettingsMain />} />
        : ui.settingsPath === SETTINGS_MACHINES_PATH
          ? <P.Frame top={top} rail={rail} sidebar={ui.sidebarOpen ? settingsNav : null}
              main={<MachinesSettingsMain machineId={ui.settingsSearch?.machine ?? null} onSelect={(machine) => setUi({ settingsSearch: { machine } })} />} />
        : ui.settingsPath === SETTINGS_ARCHIVED_PATH
          ? <P.Frame top={top} rail={rail} sidebar={ui.sidebarOpen ? settingsNav : null} main={<ArchivedThreadsMain />} />
        : ui.settingsPath === SETTINGS_PROJECTS_PATH
          ? <P.Frame top={top} rail={rail} sidebar={ui.sidebarOpen ? settingsNav : null}
              main={<ProjectsSettingsMain projectId={ui.settingsSearch?.projectId ?? null} onSelect={(projectId) => setUi({ settingsSearch: { projectId } })} />} />
        : ui.settingsPath === SETTINGS_DEVELOPER_PATH
          ? <P.Frame top={top} rail={rail} sidebar={ui.sidebarOpen ? settingsNav : null} main={<DeveloperSettingsMain />} />
        : (ui.settingsPath ?? SETTINGS_PROVIDERS_PATH) === SETTINGS_PROVIDERS_PATH
          ? <ProvidersMode ui={ui} setUi={setUi} top={top} rail={rail} nav={settingsNav} />
          : <P.Frame top={top} rail={rail} sidebar={ui.sidebarOpen ? settingsNav : null} main={<PlannedSettingsPage label={settingsSection(ui.settingsPath!)?.label ?? "Settings"} />} />
    );
  } else {
    screen = (
      <>
        <P.Frame top={<P.TopBar>{topLeft}{topRight}</P.TopBar>} rail={rail} sidebar={sidebar} main={mainArea} />
        {newBot && <NewBotDialog onClose={() => setNewBot(false)} onCreated={(botId) => { setNewBot(false); setUi({ mode: "bots", botId, panelThreadId: null }); }}
          initial={scene === "2PU-1" ? { name: "Reviewer", purpose: "Reviews every PR before merge and asks me when unsure.", face: { shape: "squircle", color: "goat", goat: true } } : undefined} />}
      </>
    );
  }
  return (
    <div data-desktop={desktop ? "" : undefined} style={{ height: "100%" }}>
      {screen}
      {commandPalette}
    </div>
  );
}

function Disconnected() {
  const connection = useHostSelector((s) => s.connection, Object.is);
  return (
    <div style={{ flex: 1, display: "flex", alignItems: "center", justifyContent: "center", color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 13 }}>
      {connection === "open" ? "Loading bots…" : "Not connected to GOAT host. Messages you send wait here until it connects."}
    </div>
  );
}

// ---------------------------------------------------------------- sidebar

function BotSidebar({ rows, ui, setUi, onNewBot, onOpenPalette }: { rows: BotRowData[]; ui: ReturnType<typeof useUi>[0]; setUi: ReturnType<typeof useUi>[1]; onNewBot: () => void; onOpenPalette: () => void }) {
  const pinned = ui.pinned.map((id) => rows.find((r) => r.botId === id)).filter((r): r is BotRowData => !!r);
  const rest = sortBots(rows.filter((r) => !ui.pinned.includes(r.botId)));
  const needs = rest.filter((r) => r.state === "needs-you");
  const others = rest.filter((r) => r.state !== "needs-you");
  const [needsOpen, setNeedsOpen] = useState(true);
  const [dragging, setDragging] = useState<string | null>(null);
  const { now } = useHostContext();
  const select = (id: string) => setUi({ mode: "bots", botId: id, panelThreadId: null });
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
      <P.SidebarSearch search={btn("Search & commands (⌘K)", onOpenPalette, { title: "Search & commands (⌘K)", "data-command-palette-trigger": "" })} compose={btn("New bot", onNewBot, { title: "New bot" })} />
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
        <div {...(dropOnTiles() as object)} data-pin-slot="" style={{ margin: "2px 0 8px", height: 44, borderRadius: 12, background: "var(--goat2-input-bg, #EDEDED)", color: "var(--goat2-faint, #8F8F8F)", display: "flex", alignItems: "center", justifyContent: "center", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12 }}>Drag here to pin</div>
      ))}
      <div {...(dropOnList as object)} style={{ display: "flex", flexDirection: "column", minHeight: 0, overflow: "auto", flex: 1 }}>
        {needs.length > 0 && <P.SectionHeaderCount label="Needs you" count={needs.length} root={btn(needsOpen ? "Collapse Needs you" : "Expand Needs you", () => setNeedsOpen((v) => !v), { "aria-expanded": needsOpen })} />}
        {needsOpen && needs.map(row)}
        {others.length > 0 && <P.SectionHeader label="Bots" />}
        {others.map(row)}
      </div>
    </P.Sidebar>
  );
}

/** The rail avatar menu's Settings sections: every live one, in the Settings nav order. */
const LIVE_SETTINGS_SECTIONS = SETTINGS_GROUPS.flatMap((group) => group.sections).filter((section) => section.live);

function RailSearchPopover({ rows, railBots, onAdd, onClose }: { rows: BotRowData[]; railBots: string[]; onAdd: (id: string) => void; onClose: () => void }) {
  const [q, setQ] = useState("");
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const down = (e: PointerEvent) => { if (!ref.current?.contains(e.target as Node)) onClose(); };
    const key = (e: KeyboardEvent) => { if (e.key === "Escape") onClose(); };
    document.addEventListener("pointerdown", down); document.addEventListener("keydown", key);
    return () => { document.removeEventListener("pointerdown", down); document.removeEventListener("keydown", key); };
  }, [onClose]);
  const list = rows.filter((r) => r.name.toLowerCase().includes(q.trim().toLowerCase()));
  // Values from 1KL4-1 (rail "…" → search popover).
  return (
    <div ref={ref} role="dialog" aria-label="Add a bot to the rail" data-rail-search="" style={{ position: "absolute", left: 36, top: -64, zIndex: 20, width: 280, background: "var(--goat2-surface, #FFFFFF)", borderRadius: 12, boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px, #0000001A 0px 8px 24px", padding: 8, boxSizing: "border-box", fontFamily: '"SF Pro", system-ui, sans-serif' }}>
      <div style={{ display: "flex", alignItems: "center", gap: 8, height: 34, borderRadius: 8, background: "var(--goat2-surface-muted, #F3F3F3)", paddingInline: 10 }}>
        <svg width="14" height="14" viewBox="0 0 24 24"><circle cx="11.5" cy="11.5" r="9.5" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="1.75" strokeLinecap="round" /><path d="M18.217 18.218L22 22" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="1.75" strokeLinecap="round" /></svg>
        <input autoFocus value={q} onChange={(e) => setQ(e.target.value)} aria-label="Search bots" style={{ all: "unset", flex: 1, fontSize: 14, lineHeight: "20px", color: "var(--goat2-ink, #0D0D0D)" }} />
      </div>
      <div style={{ color: "var(--goat2-faint, #8F8F8F)", fontSize: 12, lineHeight: "16px", padding: "10px 10px 6px" }}>Add to rail</div>
      {list.map((r) => {
        const onRail = r.role === "main" || railBots.includes(r.botId);
        return (
          <div key={r.botId} {...btn(onRail ? `${r.name} is on the rail` : `Add ${r.name} to the rail`, () => { if (!onRail) onAdd(r.botId); })} data-rail-option={r.botId}
            style={{ display: "flex", alignItems: "center", gap: 10, height: 44, borderRadius: 8, paddingInline: 8, background: "transparent" }}
            onPointerEnter={(e) => { e.currentTarget.style.background = "var(--goat2-surface-muted, #F3F3F3)"; }} onPointerLeave={(e) => { e.currentTarget.style.background = "transparent"; }}>
            <Face bot={r} size={28} />
            <div style={{ flex: 1, minWidth: 0 }}>
              <div style={{ fontSize: 13, lineHeight: "16px", color: "var(--goat2-ink, #0D0D0D)" }}>{r.name}</div>
              <div style={{ fontSize: 12, lineHeight: "16px", color: "var(--goat2-faint, #8F8F8F)", whiteSpace: "nowrap", overflow: "hidden", textOverflow: "ellipsis" }}>{r.role === "main" ? "Main bot · always on the rail" : r.line}</div>
            </div>
            {onRail
              ? <svg width="14" height="14" viewBox="0 0 24 24"><path d="M5 12l5 5L20 7" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" /></svg>
              : <svg width="14" height="14" viewBox="0 0 24 24"><path d="M12 5v14M5 12h14" fill="none" stroke="var(--goat2-muted, #5D5D5D)" strokeWidth="2" strokeLinecap="round" /></svg>}
          </div>
        );
      })}
      <div style={{ borderTop: "1px solid var(--goat2-border, #ECECEC)", margin: "6px 2px 0", padding: "10px 8px 4px", color: "var(--goat2-faint, #8F8F8F)", fontSize: 12, lineHeight: "16px" }}>Only the main bot is on the rail by default.</div>
    </div>
  );
}

// ---------------------------------------------------------------- chat

/** Settings > GOAT Bot: the bot's model (board 1QYE-2), the same picker and change_thread as the composer. */
function BotSettingsPage({ bot }: { bot: BotRowData | null }) {
  const { change, error, selection } = useThreadModelChange(bot?.threadId ?? null, bot?.card?.engine.modelSelection);
  const locked = useProviderLock(bot?.card);
  if (!bot) return <div style={{ padding: 32, color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 13 }}>Loading bots…</div>;
  return <BotSettingsMain name={bot.name} purpose={bot.purpose || null} selection={selection ?? DEFAULT_SELECTION} onChange={change} error={error} locked={locked} />;
}

function BotModelPicker({ bot, openRequestNonce }: { bot: BotRowData; openRequestNonce?: number }) {
  const { change, error, selection, applying } = useThreadModelChange(bot.threadId, bot.card?.engine.modelSelection);
  const locked = useProviderLock(bot.card);
  return <ModelChip selection={selection ?? DEFAULT_SELECTION} onChange={change} label={bot.name} error={error} applying={applying} locked={locked} {...(openRequestNonce !== undefined ? { openRequestNonce } : {})} />;
}

const BOT_NO_STREAMING: Readonly<Record<string, string>> = {};
const BOT_NO_RUNNING: Readonly<Record<string, TurnItem>> = {};

export function BotChat({ bot, onOpenTask }: { bot: BotRowData; onOpenTask: (id: string) => void }) {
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
  const timelinePrompts = useMemo(() => {
    if (!view) return [];
    const out: string[] = [];
    for (const line of view.lines) {
      if (line.type === "item.completed" && isKnownTurnItem(line.item) && line.item.type === "user_message" && line.item.text.trim().length > 0) {
        out.push(line.item.text.trim());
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
  // Needs-you dock (structure/70): the bot's asks are answered in the composer's top drawer, not in the transcript.
  const dock = useComposerDock({
    threadId: bot.threadId,
    openRequests: thread.openRequests,
    requestItems: thread.requestItems,
    hasOlder: thread.hasOlder,
    draft,
    setDraft,
    suspended: editing !== null,
  });
  const triggers = useV1ComposerTriggers({
    cwd: bot.card?.engine.cwd ?? null,
    threadId: bot.threadId,
    providers: providerEntries,
    sideChatAvailable: false,
    canFork: false,
    suspended: editing !== null || dock.active === "question" || dock.inputDisabled,
    editorRef: inputRef,
    onOpenModelPicker: () => setModelPickerNonce((n) => n + 1),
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
  const modelSelection = bot.card?.engine.modelSelection ?? DEFAULT_SELECTION;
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
      }),
    [snap.connection, snap.everConnected, snap.disconnectCount, snap.intentionallyClosed, snap.demo, fenced, providerUsage, view?.lines, bot.card?.status],
  );
  const runCommand = async (body: Parameters<typeof client.command>[0]) => {
    setError(null);
    const r = await client.command(body);
    if (!r.ok) setError(r.error?.message ?? "The host did not take this.");
    return r;
  };
  const send = async () => {
    if (fenced) return;
    if (editing && bot.threadId) {
      const text = editingDraft.trim();
      if (!text) return;
      const r = await runCommand({ type: "edit_queued", threadId: bot.threadId, inputId: editing, text });
      if (r.ok) { setEditing(null); setEditingDraft(""); }
      return;
    }
    // A question in the dock: Enter answers it (Next question / Submit).
    if (dock.active === "question") { await dock.beforeSend(); return; }
    const snapshot = composer.snapshotForSend();
    const expanded = composer.buildSubmitPayload(snapshot.text).trim();
    // While a model change is pending the message stays in the composer (sending would race the change); an open
    // approval is declined only when the message really goes out.
    if (!expanded || modelChangePending(bot.threadId)) return;
    if (!(await dock.beforeSend())) return;
    if (modelChangePending(bot.threadId)) return;
    client.sendMessage(bot.threadId ? { threadId: bot.threadId, botId: bot.botId } : { botId: bot.botId }, expanded, followUpModeOf(bot.card));
    // Text typed while the approval was being declined stays.
    composer.recordSent(expanded);
    composer.clearAfterSend(snapshot.text, snapshot.largePastes);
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
      items.push(
        <P.SentMessage key={o.clientRequestId} text={o.text} status={status}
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
          return (
            <div key={o.clientRequestId} data-outbox={o.status} className="flex min-w-0 justify-end gap-2 text-muted-foreground text-xs">
              <span className="min-w-8 max-w-60 shrink truncate" title={o.text}>{o.text}</span>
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

  const transcript =
    bot.threadId && view ? (
      // Scoped strictly to the transcript lane: Paper bot-home shell (header, sidebar, composer) stays outside [data-v1].
      <V1Boundary
        data-bot-timeline={bot.threadId}
        data-transcript=""
        style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, width: "100%" }}
      >
        <V1ThreadTimeline
          threadId={bot.threadId}
          variant="bot"
          lines={view.lines}
          streaming={fenced ? BOT_NO_STREAMING : view.streaming}
          streamKinds={view.streamKinds}
          running={fenced ? BOT_NO_RUNNING : view.running}
          stopped={fenced}
          cwd={bot.card?.engine.cwd}
          onOpenThread={onOpenTask}
          awaitingUser={dock.active === "approval" ? "approval" : dock.active === "question" ? "input" : null}
          history={{ hasOlder: thread.hasOlder, loading: view.pageReqId !== null, error: view.pageError ?? null, onLoadOlder: () => client.readOlder(bot.threadId!) }}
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
        rows={queueOpen ? queued.map((q, i) => (
          <P.QueueRow
            key={q.inputId}
            text={q.text}
            steerLabel={running ? "Steer" : i === 0 ? "Send now" : null}
            grip={{
              "aria-label": "Reorder queued message (arrow keys)",
              tabIndex: 0,
              role: "button",
              onKeyDown: (e) => {
                const ids = queued.map((x) => x.inputId);
                const j = e.key === "ArrowUp" ? i - 1 : e.key === "ArrowDown" ? i + 1 : -1;
                if (j < 0 || j >= ids.length || !bot.threadId) return;
                e.preventDefault();
                [ids[i], ids[j]] = [ids[j]!, ids[i]!];
                void runCommand({ type: "reorder_queued", threadId: bot.threadId, inputIds: ids });
              },
            }}
            edit={btn("Edit queued message", () => { setEditing(q.inputId); setEditingDraft(q.text); })}
            steer={running || i === 0
              ? btn(
                  running ? "Steer now" : "Send now (the queue resumes from the first message)",
                  () => bot.threadId && void runCommand(running ? { type: "promote_to_steer", threadId: bot.threadId, inputId: q.inputId } : { type: "resume_queue", threadId: bot.threadId }),
                )
              : { "aria-hidden": true, "data-hidden": true }}
            remove={btn("Delete queued message", () => bot.threadId && void runCommand({ type: "cancel_queued", threadId: bot.threadId, inputId: q.inputId }))}
          />
        )) : null}
      />
    </div>
  ) : null;

  const activeDraft = editing !== null ? editingDraft : draft;
  const canSend = (editing !== null ? editingDraft.trim() !== "" : composer.hasContent) && !fenced;
  const sendBtn = (
    <div
      {...(btn(
        editing ? "Save queued message" : running ? "Send (queues behind the running turn)" : "Send",
        () => void send(),
        { "aria-disabled": !canSend, "data-send": "" },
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
  const stopAndSend =
    running && bot.threadId ? (
      <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
        {(composer.hasContent || editing !== null) && sendBtn}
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
      composer={<div style={{ alignItems: "center", backgroundColor: "var(--goat2-canvas, #FFFFFF)", color: "var(--goat2-ink, #0D0D0D)", display: "flex", flexDirection: "column", width: "100%" }}>
        <StatusBanners items={statusBanners} maxWidth={700} paddingInline={24} />
        {dock.error && <div role="alert" style={{ color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, padding: "0 24px 6px", maxWidth: 700, width: "100%", boxSizing: "border-box" }}>{dock.error}</div>}
        {(error || editing) && (
          <div role={error ? "alert" : undefined} style={{ color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, padding: "0 24px 6px", maxWidth: 700, width: "100%", boxSizing: "border-box" }}>
            {error ?? <>Editing a queued message · <span {...(btn("Cancel editing", () => { setEditing(null); setEditingDraft(""); }) as object)} style={{ textDecoration: "underline" }}>Cancel</span></>}
          </div>
        )}
        {queueBanner}
        <V1ThreadComposer
          variant="bot"
          prompt={activeDraft}
          forceExpanded={editing !== null || composer.largePastes.length > 0}
          drawer={dock.drawer}
          triggerMenu={<V1ComposerTriggerMenu open={triggers.open} triggerKind={triggers.trigger?.kind ?? null} items={triggers.items} highlightedIndex={triggers.highlightedIndex} isLoading={triggers.isLoading} emptyMessage={triggers.emptyMessage} onHighlightIndex={triggers.setHighlightedIndex} onSelect={triggers.selectItem} onDismiss={triggers.dismiss} />}
          stashBadge={!editing && dock.active !== "question" && composer.stashEntries.length > 0 ? <V1ComposerStashBadge count={composer.stashEntries.length} menuOpen={composer.stashMenuOpen} onToggleMenu={() => composer.setStashMenuOpen((open) => !open)} /> : null}
          stashMenu={!editing && dock.active !== "question" && composer.stashMenuOpen ? <V1ComposerStashMenu entries={composer.stashEntries} shortcutLabel={composer.stashShortcutLabel} onRestore={composer.restoreStashEntry} onDelete={composer.deleteStashEntry} onClose={() => composer.setStashMenuOpen(false)} /> : null}
          input={
            <V1ComposerEditor
              ref={inputRef}
              value={activeDraft}
              placeholder={dock.placeholder ?? `Message ${bot.name}`}
              ariaLabel={`Message ${bot.name}`}
              disabled={dock.inputDisabled}
              largePastes={editing !== null ? [] : composer.largePastes}
              onChange={editing !== null ? setEditingDraft : dock.onInput}
              onSubmit={() => void send()}
              onTriggerEvent={triggers.onTriggerEvent}
              onEditorKeyDown={triggers.onEditorKeyDown}
              onHistoryNavigate={(dir) => (editing !== null || dock.active === "question" ? false : composer.navigateHistory(dir))}
              onStash={() => (editing !== null || dock.active === "question" ? false : composer.stashCurrentDraft())}
              {...(editing === null ? { onLargePaste: composer.handleLargePaste, onRemoveLargePaste: composer.removeLargePaste, onExpandLargePaste: composer.expandLargePaste } : {})}
            />
          }
          attachments={{ title: plannedTooltip("attachments") }}
          picker={<div style={{ display: "flex", alignItems: "center", gap: 4, flexShrink: 0 }}><BotModelPicker bot={bot} openRequestNonce={modelPickerNonce} />{bot.threadId ? <ContextUsageRing usage={contextUsage} modelName={modelSelection.model} /> : null}</div>}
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

function Overview({ bot, scene, onOpenTask, onEdit }: { bot: BotRowData; scene: string | null; onOpenTask: (id: string) => void; onEdit: () => void }) {
  const hostState = useHostSelector((s) => s.state, (a, b) => a.cards === b.cards);
  const { now } = useHostContext();
  const parent = useThread(bot.threadId);
  const workers = bot.threadId ? workerThreads(hostState, bot.threadId) : [];
  const childTimes = new Map<string, string>();
  for (const e of parent.entries) if (e.kind === "child" && e.reported) childTimes.set(e.childThreadId, duration(e.at, e.reported.at));
  return (
    <P.Panel>
      <P.PanelHeader face={<Face bot={bot} size={44} live />} name={bot.name} purpose={bot.purpose} edit={btn(`${bot.name} settings`, onEdit, { title: `${bot.name} settings` })} editIcon={<P.PanelEditIcon />} />
      <P.PanelTabs home={{ "aria-selected": true, role: "tab" }} library={plannedProps("library-memory")} />
      {scene === "U8-1" && <P.AsleepCard wake={plannedProps("machines")} other={plannedProps("machines")} />}
      <P.PanelSection label="Machines" extra={<Planned id="machines" style={{ marginLeft: 6 }} />}>{null}</P.PanelSection>
      {workers.length > 0 && (
        <P.PanelSectionCount label="Tasks" count={workers.length}>
          {workers.map((c) => (
            <P.TaskRow key={c.id} icon={c.status === "running" ? <span data-spin="" style={{ display: "inline-flex" }}><P.TaskRunningIcon /></span> : <P.TaskDoneIcon />}
              title={c.title} meta={c.status === "running" ? "Working" : childTimes.get(c.id) ?? shortTime(c.updatedAt, now()).toLowerCase()}
              root={btn(c.title, () => onOpenTask(c.id), { "data-task": c.id })} />
          ))}
        </P.PanelSectionCount>
      )}
      <P.RoutinesSection extra={<Planned id="routines" style={{ marginLeft: 6 }} />} />
    </P.Panel>
  );
}

/** The face gallery's faces (board 2D0-1): v1's face engine in a given state. */
function GalleryFace({ face, size, state }: { face: Parameters<RenderFace>[0]; size: number; state: Parameters<RenderFace>[2] }) {
  return <V1BotFaceAt shape={face.shape} color={face.color} main={face.main} size={size} place="list" state={state} />;
}
