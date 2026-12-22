import { beginNewThreadDraft } from "../newThreadDraft.ts";
// Unified 4-group · 13-page Settings router with permanent legacy redirects, ?scopeMachine= preservation,
// first-class Fleet / Machines / Devices pages inside Settings, and universal returnContext wiring (IA-RULE-02/03/04).
// The lazy English strings this screen names (src/i18n/groups, P14-4b): registered before any of its modules render.
import "../i18n/groups/settings.ts";
import "../i18n/groups/bot.ts";
import "../i18n/groups/devices.ts";
import "../i18n/groups/help.ts";
import { Suspense, createElement, lazy, useEffect, useState, type ComponentType, type ReactNode } from "react";
import * as P from "../paper/parts.tsx";
import { TopBarTitle } from "../shell/TopBar.tsx";
import type { BotRowData } from "../host/store.ts";
import type { ThreadCard } from "../host/wire.ts";
import { buildReturnPatch, resetRailPrefs, type SettingsReturnContext, type UiState, type UiStore } from "../ui-state/uiState.ts";
import { useWebLocale, useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { SkillsMcpSettingsScreen, V1Boundary } from "../surfaces.ts";
import {
  SETTINGS_ACCOUNT_PATH,
  SETTINGS_APPEARANCE_PATH,
  SETTINGS_BOTS_CHANNELS_PATH,
  SETTINGS_BROWSER_PATH,
  SETTINGS_COMPUTER_USE_PATH,
  SETTINGS_DEVICES_PATH,
  SETTINGS_FLEET_PATH,
  SETTINGS_GENERAL_PATH,
  SETTINGS_MACHINES_PATH,
  SETTINGS_MEMORY_STORAGE_PATH,
  SETTINGS_PROJECTS_GIT_PATH,
  SETTINGS_PROVIDERS_PATH,
  SETTINGS_SECRETS_PATH,
  SETTINGS_SECURITY_SYSTEM_PATH,
  SETTINGS_SKILLS_MCP_PATH,
  parseSettingsChannel,
  resolveSettingsRoute,
  withPreservedScope,
  type FleetSettingsTab,
  type GeneralSettingsTab,
  type MemoryStorageTab,
  type SecuritySystemTab,
} from "./SettingsMode.tsx";
import { SettingsNav, settingsSection, settingsSectionDisplayLabel, type SettingsNavReturnProps } from "./SettingsNav.tsx";
import { ControlSettingsHub, controlPathForTab, controlTabForPath } from "./ControlSettingsPage.tsx";
import type { GeneralSettingsMain as GeneralPage } from "./GeneralSettingsPage.tsx";
import type { AccountSettingsMain as AccountPage } from "./AccountSettingsPage.tsx";
import type { AppearanceSettingsMain as AppearancePage } from "./AppearanceSettingsPage.tsx";
import type { BrowserSettingsMain as BrowserPage } from "./BrowserSettingsPage.tsx";
import type { ComputerUseSettingsMain as ComputerUsePage } from "./ComputerUseSettingsPage.tsx";
import type { ProvidersSettingsMain as ProvidersPage } from "./ProvidersSettingsPage.tsx";
import type { BotsChannelsSettingsMain as BotsChannelsPage } from "./BotsChannelsSettingsPage.tsx";
import type { ProjectsGitSettingsMain as ProjectsGitPage } from "./ProjectsGitSettingsPage.tsx";
import type { MemoryStorageSettingsMain as MemoryStoragePage } from "./MemoryStorageSettingsPage.tsx";
import type { SecuritySystemSettingsMain as SecuritySystemPage, VaultSecretsPage as VaultSecrets } from "./SecuritySystemSettingsPage.tsx";
import type { FleetSettingsMain as FleetPage } from "./FleetSettingsPage.tsx";
import type { MachinesSettingsMain as MachinesPage } from "./MachinesSettingsPage.tsx";
import type { DevicesSettingsMain as DevicesPage } from "./DevicesSettingsPage.tsx";
import { preloadWhenIdle, type DeferredSurface } from "../deferredSurface.ts";
import { allowsSpeculativeLoad, navigatorConnection } from "../lib/hoverPrefetch.ts";
import { runPerceivedPerfPrewarm } from "../lib/perceivedPerfPrewarm.ts";
import { resolveLiveFleetHubCallbacks } from "../fleet/fleetControlClient.ts";
import { parseMachinesSubpage } from "./machines/MachinesSubpages.tsx";
import { SettingsScopeProvider } from "./settingsScope.tsx";
import { SettingsScopeFrame } from "./SettingsScopeFrame.tsx";
import { LazyRouteLoaded, RootErrorBoundary } from "../components/RootErrorBoundary.tsx";
import { RouteSuspenseFallback } from "../components/RouteSuspenseFallback.tsx";

// P14-4b: each Settings page is its own chunk (2.9 MB of pages before, parsed whichever page opened). A page whose chunk
// has not arrived suspends (React.lazy) in the route's Suspense below, which shows the route placeholder and holds back
// LazyRouteLoaded until the page commits, so the route's chunk reload guard stays set until then and a chunk that fails
// reloads the page once, then shows the route's error (as a lazy route's chunk does). A page already loaded (the idle
// preload once Settings opened) renders at once, without a placeholder frame.
/** A page's props: none (an empty object) for a page without any, the props without undefined for optional ones. */
type PageProps<C extends (...args: never[]) => unknown> = Parameters<C> extends [] ? object : NonNullable<Parameters<C>[0]>;
function settingsPage<P extends object>(load: () => Promise<ComponentType<P>>): ComponentType<P> & DeferredSurface {
  let loaded: ComponentType<P> | null = null;
  let loading: Promise<{ default: ComponentType<P> }> | null = null;
  // A failed fetch is not kept here (the next preload fetches again); a LazyPage that rendered keeps its own failure, as
  // every lazy route does, until Reload. A new LazyPage per failure would loop: a suspended mount that never committed
  // runs its useState initializer again on each retry, so it would fetch again on every rejection.
  const fetchPage = () =>
    (loading ??= load().then(
      (component) => {
        loaded = component;
        return { default: component };
      },
      (error: unknown) => {
        loading = null;
        throw error;
      },
    ));
  const LazyPage = lazy(fetchPage) as unknown as ComponentType<P>;
  function SettingsPage(props: P) {
    // One element type for this mount's lifetime, so the page never remounts when its chunk arrives.
    const [Page] = useState<ComponentType<P>>(() => loaded ?? LazyPage);
    return createElement(Page, props);
  }
  return Object.assign(SettingsPage, { preload: () => fetchPage().then(() => undefined) });
}
const GeneralSettingsMain = settingsPage<PageProps<typeof GeneralPage>>(() => import("./GeneralSettingsPage.tsx").then((m) => m.GeneralSettingsMain));
const AccountSettingsMain = settingsPage<PageProps<typeof AccountPage>>(() => import("./AccountSettingsPage.tsx").then((m) => m.AccountSettingsMain));
const AppearanceSettingsMain = settingsPage<PageProps<typeof AppearancePage>>(() => import("./AppearanceSettingsPage.tsx").then((m) => m.AppearanceSettingsMain));
const BrowserSettingsMain = settingsPage<PageProps<typeof BrowserPage>>(() => import("./BrowserSettingsPage.tsx").then((m) => m.BrowserSettingsMain));
const ComputerUseSettingsMain = settingsPage<PageProps<typeof ComputerUsePage>>(() => import("./ComputerUseSettingsPage.tsx").then((m) => m.ComputerUseSettingsMain));
const ProvidersSettingsMain = settingsPage<PageProps<typeof ProvidersPage>>(() => import("./ProvidersSettingsPage.tsx").then((m) => m.ProvidersSettingsMain));
const BotsChannelsSettingsMain = settingsPage<PageProps<typeof BotsChannelsPage>>(() => import("./BotsChannelsSettingsPage.tsx").then((m) => m.BotsChannelsSettingsMain));
const ProjectsGitSettingsMain = settingsPage<PageProps<typeof ProjectsGitPage>>(() => import("./ProjectsGitSettingsPage.tsx").then((m) => m.ProjectsGitSettingsMain));
const MemoryStorageSettingsMain = settingsPage<PageProps<typeof MemoryStoragePage>>(() => import("./MemoryStorageSettingsPage.tsx").then((m) => m.MemoryStorageSettingsMain));
const SecuritySystemSettingsMain = settingsPage<PageProps<typeof SecuritySystemPage>>(() => import("./SecuritySystemSettingsPage.tsx").then((m) => m.SecuritySystemSettingsMain));
const VaultSecretsPage = settingsPage<PageProps<typeof VaultSecrets>>(() => import("./SecuritySystemSettingsPage.tsx").then((m) => m.VaultSecretsPage));
const FleetSettingsMain = settingsPage<PageProps<typeof FleetPage>>(() => import("./FleetSettingsPage.tsx").then((m) => m.FleetSettingsMain));
const MachinesSettingsMain = settingsPage<PageProps<typeof MachinesPage>>(() => import("./MachinesSettingsPage.tsx").then((m) => m.MachinesSettingsMain));
const DevicesSettingsMain = settingsPage<PageProps<typeof DevicesPage>>(() => import("./DevicesSettingsPage.tsx").then((m) => m.DevicesSettingsMain));

const SETTINGS_PAGES: ReadonlyArray<DeferredSurface> = [GeneralSettingsMain, AccountSettingsMain, AppearanceSettingsMain, BrowserSettingsMain, ComputerUseSettingsMain, ProvidersSettingsMain, BotsChannelsSettingsMain, ProjectsGitSettingsMain, MemoryStorageSettingsMain, SecuritySystemSettingsMain, VaultSecretsPage, FleetSettingsMain, MachinesSettingsMain, DevicesSettingsMain];

const SETTINGS_PAGE_BY_PATH: ReadonlyMap<string, DeferredSurface> = new Map<string, DeferredSurface>([
  [SETTINGS_GENERAL_PATH, GeneralSettingsMain],
  [SETTINGS_ACCOUNT_PATH, AccountSettingsMain],
  [SETTINGS_APPEARANCE_PATH, AppearanceSettingsMain],
  [SETTINGS_BROWSER_PATH, BrowserSettingsMain],
  [SETTINGS_COMPUTER_USE_PATH, ComputerUseSettingsMain],
  [SETTINGS_PROVIDERS_PATH, ProvidersSettingsMain],
  [SETTINGS_BOTS_CHANNELS_PATH, BotsChannelsSettingsMain],
  [SETTINGS_PROJECTS_GIT_PATH, ProjectsGitSettingsMain],
  [SETTINGS_MEMORY_STORAGE_PATH, MemoryStorageSettingsMain],
  [SETTINGS_SECURITY_SYSTEM_PATH, SecuritySystemSettingsMain],
  [SETTINGS_SECRETS_PATH, VaultSecretsPage],
  [SETTINGS_FLEET_PATH, FleetSettingsMain],
  [SETTINGS_MACHINES_PATH, MachinesSettingsMain],
  [SETTINGS_DEVICES_PATH, DevicesSettingsMain],
]);

function prewarmSettingsSection(path: string): void {
  const resolved = resolveSettingsRoute(path);
  const canonical = resolved.kind === "settings" ? resolved.canonicalPath : path;
  const surface = SETTINGS_PAGE_BY_PATH.get(canonical);
  if (!surface) return;
  void runPerceivedPerfPrewarm("settings-section", canonical, () => surface.preload()).catch(() => undefined);
}

// This chunk loads when Settings first opens; the pages the person did not open follow when the page is idle,
// gated by allowsSpeculativeLoad so Save-Data / cellular / slow connections never eagerly download 14 chunks.
if (allowsSpeculativeLoad(navigatorConnection())) {
  preloadWhenIdle(SETTINGS_PAGES);
}

const MODE_LABEL_KEYS: Readonly<Record<SettingsReturnContext["mode"], WebTranslationKey>> = {
  bots: "settings.section.bots",
  threads: "nav.threads",
  inbox: "nav.inbox",
  fleet: "nav.fleet",
  usage: "nav.usage",
  routines: "nav.routines",
  pulls: "nav.pulls",
  media: "mediaGen.nav",
  artifacts: "artifacts.nav",
  terminals: "nav.terminals",
};

function resolveReturnControl(
  ui: UiState,
  rows: readonly BotRowData[],
  setUi: UiStore["set"],
  webT: (key: WebTranslationKey) => string,
): SettingsNavReturnProps | null {
  const ctx: SettingsReturnContext | null =
    ui.returnContext ?? (ui.returnTo ? { mode: "bots", botId: ui.returnTo.botId } : null);
  if (!ctx) return null;
  const matchedBot = ctx.mode === "bots" && ctx.botId ? rows.find((r) => r.botId === ctx.botId) : null;
  const label = matchedBot?.name ?? webT(MODE_LABEL_KEYS[ctx.mode]);
  return {
    label,
    targetId: ctx.mode === "bots" ? (ctx.botId ?? "main") : ctx.mode,
    onReturn: () => setUi(buildReturnPatch(ctx)),
    onDismiss: () => setUi({ returnContext: null, returnTo: null }),
  };
}

export function SettingsRouteContent({
  ui,
  setUi,
  rail,
  renderTopBar,
  responsiveSidebar,
  wrapFrameSidebar,
  settingsHash,
  setSettingsHash,
  railCustomized,
  rows,
  cards,
  memoryReviewPending,
  recoveryRoute,
}: {
  ui: UiState;
  setUi: UiStore["set"];
  rail: ReactNode;
  renderTopBar: (title: ReactNode) => ReactNode;
  responsiveSidebar: { effectiveOpen: boolean; overlayOpen: boolean; closeOverlay: () => void };
  wrapFrameSidebar: (content: ReactNode) => ReactNode;
  settingsHash: string;
  setSettingsHash: (hash: string) => void;
  railCustomized: boolean;
  rows: BotRowData[];
  cards: Record<string, ThreadCard>;
  memoryReviewPending: boolean;
  recoveryRoute: string;
}) {
  const locale = useWebLocale();
  const webT = useWebT();
  const resolved = resolveSettingsRoute(ui.settingsPath ?? SETTINGS_GENERAL_PATH, ui.settingsSearch, settingsHash);

  // Permanent mode redirects (/settings/routines -> Routines)
  // oxlint-disable-next-line goat/react-effect-budget -- executes permanent redirect when navigating to retired Dual-Home settings paths
  useEffect(() => {
    if (resolved.kind === "redirect-mode") {
      setUi({ settingsPath: SETTINGS_GENERAL_PATH, ...resolved.patch });
    }
  }, [resolved.kind, ui.settingsPath, setUi]);

  const activeSettingsPath = resolved.kind === "settings" ? resolved.canonicalPath : SETTINGS_GENERAL_PATH;
  const resolvedSearch = resolved.kind === "settings" ? resolved.search : (ui.settingsSearch ?? {});
  const resolvedAnchor = resolved.kind === "settings" ? resolved.anchor : undefined;
  const selectedScopeMachineId = ui.settingsSearch?.scopeMachine ?? null;

  const navigateSettings = (targetPath: string, hash?: string, extraSearch?: Record<string, string>) => {
    const next = resolveSettingsRoute(targetPath, withPreservedScope(ui.settingsSearch, extraSearch), hash);
    if (next.kind === "redirect-mode") {
      setUi(next.patch);
      if (responsiveSidebar.overlayOpen) responsiveSidebar.closeOverlay();
      return;
    }
    setSettingsHash(hash ?? (next.anchor ? `#${next.anchor}` : ""));
    setUi({
      settingsPath: next.canonicalPath,
      settingsSearch: withPreservedScope(ui.settingsSearch, next.search),
    });
    if (responsiveSidebar.overlayOpen) responsiveSidebar.closeOverlay();
  };

  // Tab clicks always land on the canonical page path: legacy entry paths (/settings/memory, /settings/about,
  // /settings/notifications, /fleet, ...) pin their tab in resolveSettingsRoute, so keeping them would ignore the click.
  const selectSettingsTab = (canonicalPath: string, tab: string, hash: string) => {
    setSettingsHash(hash);
    setUi((s) => ({ settingsPath: canonicalPath, settingsSearch: withPreservedScope(s.settingsSearch, { tab }) }));
  };

  const onSelectScopeMachine = (nodeId: string | null) => {
    setUi((s) => {
      const nextSearch: Record<string, string> = { ...(s.settingsSearch ?? {}) };
      if (nodeId) nextSearch.scopeMachine = nodeId;
      else delete nextSearch.scopeMachine;
      return { settingsSearch: nextSearch };
    });
  };

  const activeSettingsSection = settingsSection(activeSettingsPath);
  const activeSettingsLabel = activeSettingsSection
    ? settingsSectionDisplayLabel(activeSettingsSection, locale, webT)
    : webT("settings.section.general");

  const top = renderTopBar(
    <TopBarTitle>{webT("settings.topbar.breadcrumb", { section: activeSettingsLabel })}</TopBarTitle>,
  );

  const returnControl = resolveReturnControl(ui, rows, setUi, webT);
  const settingsNav = (
    <SettingsNav
      path={activeSettingsPath}
      currentSearch={ui.settingsSearch}
      memoryReviewPending={memoryReviewPending}
      returnControl={returnControl}
      onOpen={(path, hash) => navigateSettings(path, hash)}
      onPrewarmSection={prewarmSettingsSection}
    />
  );
  const settingsSidebar = responsiveSidebar.effectiveOpen ? wrapFrameSidebar(settingsNav) : null;

  if (resolved.kind === "redirect-mode") {
    return <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<RouteSuspenseFallback />} />;
  }

  let page: ReactNode;
  switch (activeSettingsPath) {
    case SETTINGS_GENERAL_PATH: {
      const activeTab = (resolved.tab ?? "general") as GeneralSettingsTab;
      page = (
        <GeneralSettingsMain
          tab={activeTab}
          onSelectTab={(tab) => {
            selectSettingsTab(SETTINGS_GENERAL_PATH, tab, `#${tab}`);
          }}
          hash={resolvedAnchor ? `#${resolvedAnchor}` : settingsHash}
          railCustomized={railCustomized}
          onResetRail={() => setUi(resetRailPrefs())}
          onOpenSettings={(path, hash) => navigateSettings(path, hash)}
        />
      );
      break;
    }
    case SETTINGS_APPEARANCE_PATH:
      page = <AppearanceSettingsMain />;
      break;
    case SETTINGS_ACCOUNT_PATH:
      page = (
        <AccountSettingsMain
          cloudAuthEnabled={true}
          onOpenMachines={() => navigateSettings(SETTINGS_MACHINES_PATH)}
          onOpenFleetControlCenter={() => navigateSettings(SETTINGS_FLEET_PATH)}
        />
      );
      break;
    case SETTINGS_PROVIDERS_PATH:
      page = <ProvidersSettingsMain ui={ui} setUi={setUi} />;
      break;
    case SETTINGS_BOTS_CHANNELS_PATH:
      page = (
        <BotsChannelsSettingsMain
          botId={resolvedSearch.botId ?? null}
          channel={parseSettingsChannel(resolvedSearch.channel)}
          availableBots={rows.map((row) => ({ id: row.botId, name: row.name }))}
          onSelectBot={(id, machineId) =>
            setUi((s) => ({
              settingsSearch: withPreservedScope(s.settingsSearch, id ? { botId: id, ...(machineId ? { scopeMachine: machineId } : {}) } : {}),
            }))
          }
          onOpenChannel={(channel) =>
            setUi((s) => ({
              settingsSearch: withPreservedScope(s.settingsSearch, channel ? { channel } : {}),
            }))
          }
          onOpenSettings={(path) => navigateSettings(path)}
          onBotDeleted={(id) =>
            setUi((s) =>
              s.settingsSearch?.botId === id
                ? { settingsSearch: withPreservedScope(s.settingsSearch) }
                : {},
            )
          }
        />
      );
      break;
    case SETTINGS_SKILLS_MCP_PATH:
      page = (
        <V1Boundary
          data-settings-page="skills-mcp"
          style={{
            backgroundColor: "var(--surface-well, var(--background))",
            display: "flex",
            flex: "1 1 0%",
            flexDirection: "column",
            minWidth: 0,
            overflow: "auto",
            paddingBlock: 28,
          }}
        >
          <SkillsMcpSettingsScreen
            onOpenChannel={(channel) =>
              setUi((s) =>
                channel === "github"
                  ? {
                      settingsPath: SETTINGS_PROJECTS_GIT_PATH,
                      settingsHash: "source-control",
                      settingsSearch: withPreservedScope(s.settingsSearch, {}),
                    }
                  : {
                      settingsPath: SETTINGS_BOTS_CHANNELS_PATH,
                      settingsHash: undefined,
                      settingsSearch: withPreservedScope(s.settingsSearch, { channel }),
                    },
              )
            }
          />
        </V1Boundary>
      );
      break;
    case SETTINGS_PROJECTS_GIT_PATH:
      page = (
        <ProjectsGitSettingsMain
          projectId={resolvedSearch.projectId ?? null}
          onSelectProject={(projectId) =>
            setUi((s) => ({
              settingsSearch: withPreservedScope(s.settingsSearch, projectId ? { projectId } : {}),
            }))
          }
        />
      );
      break;
    case SETTINGS_MEMORY_STORAGE_PATH: {
      const activeTab = (resolved.tab ?? "memory") as MemoryStorageTab;
      page = (
        <MemoryStorageSettingsMain
          tab={activeTab}
          onSelectTab={(tab) => {
            selectSettingsTab(SETTINGS_MEMORY_STORAGE_PATH, tab, `#${tab}`);
          }}
          hash={resolvedAnchor ? `#${resolvedAnchor}` : settingsHash}
          onOpenThread={(threadId) => setUi({ mode: "threads", threadId })}
          onDeletedThread={(threadId) => setUi((s) => (s.threadId === threadId ? { threadId: null } : {}))}
        />
      );
      break;
    }
    case SETTINGS_COMPUTER_USE_PATH:
      page = (
        <ComputerUseSettingsMain
          onOpenBrowser={() => navigateSettings(SETTINGS_BROWSER_PATH)}
          onOpenPermissions={() => navigateSettings(SETTINGS_SECURITY_SYSTEM_PATH, "#os-permissions", { tab: "os-permissions" })}
          onOpenThread={(threadId) => {
            const bot = rows.find((r) => r.threadId === threadId);
            const card = cards[threadId];
            const botId = bot?.botId ?? (card?.kind === "bot" ? card.botId : null);
            setUi(botId ? { mode: "bots", botId, panelThreadId: null } : { mode: "threads", threadId });
          }}
        />
      );
      break;
    case SETTINGS_BROWSER_PATH:
      page = <BrowserSettingsMain />;
      break;
    case SETTINGS_SECRETS_PATH:
      page = <VaultSecretsPage />;
      break;
    case SETTINGS_SECURITY_SYSTEM_PATH: {
      const activeTab = (resolved.tab ?? "secrets") as SecuritySystemTab;
      page = (
        <SecuritySystemSettingsMain
          tab={activeTab}
          onSelectTab={(tab) => {
            selectSettingsTab(SETTINGS_SECURITY_SYSTEM_PATH, tab, `#${tab}`);
          }}
          onOpenComputerUse={() => navigateSettings(SETTINGS_COMPUTER_USE_PATH)}
        />
      );
      break;
    }
    case SETTINGS_FLEET_PATH: {
      const activeTab = (resolved.tab ?? "table") as FleetSettingsTab;
      page = (
        <FleetSettingsMain
          tab={activeTab}
          onSelectTab={(tab) => {
            selectSettingsTab(SETTINGS_FLEET_PATH, tab, tab === "table" ? "" : `#${tab}`);
          }}
          onOpenAccount={() => navigateSettings(SETTINGS_ACCOUNT_PATH)}
          onOpenDevices={() => navigateSettings(SETTINGS_DEVICES_PATH)}
          onOpenMachineSettings={(machineId, subpage) => {
            const extra: Record<string, string> = {};
            if (machineId) extra.machineId = machineId;
            if (subpage) extra.subpage = subpage;
            navigateSettings(SETTINGS_MACHINES_PATH, undefined, extra);
          }}
          onNewThreadMachine={(machine) => {
            beginNewThreadDraft({ intent: "explicit", machine });
            setUi({ mode: "threads", threadId: null });
            if (responsiveSidebar.overlayOpen) responsiveSidebar.closeOverlay();
          }}
          onOpenThread={(threadId) => {
            const bot = rows.find((r) => r.threadId === threadId);
            const card = cards[threadId];
            const botId = bot?.botId ?? (card?.kind === "bot" ? card.botId : null);
            setUi(botId ? { mode: "bots", botId, panelThreadId: null } : { mode: "threads", threadId });
            if (responsiveSidebar.overlayOpen) responsiveSidebar.closeOverlay();
          }}
        />
      );
      break;
    }
    case SETTINGS_MACHINES_PATH: {
      const activeHash = resolvedAnchor ? `#${resolvedAnchor}` : settingsHash;
      const activeSubpage = parseMachinesSubpage(resolvedSearch.subpage, activeHash);
      const liveHub = resolveLiveFleetHubCallbacks();
      page = (
        <MachinesSettingsMain
          machineId={resolvedSearch.machineId ?? null}
          subpage={activeSubpage}
          hash={activeHash}
          onSetHome={liveHub?.onSetHome}
          onStepDown={liveHub?.onStepDown}
          onSetVoters={liveHub?.onSetVoters}
          onSelect={(machineId) => {
            setSettingsHash("");
            setUi((s) => ({ settingsSearch: withPreservedScope(s.settingsSearch, { machineId }) }));
          }}
          onSubpageChange={(subpage) => {
            setSettingsHash(subpage ? `#machines-${subpage}` : "");
            setUi((s) => ({
              settingsSearch: withPreservedScope(
                s.settingsSearch,
                subpage ? { subpage } : resolvedSearch.machineId ? { machineId: resolvedSearch.machineId } : {},
              ),
            }));
          }}
          onOpenFleetControlCenter={() => navigateSettings(SETTINGS_FLEET_PATH)}
          listShown={resolvedSearch.list === "1"}
          onShowList={() => {
            setSettingsHash("");
            const open = resolvedSearch.machineId;
            setUi((s) => ({ settingsSearch: withPreservedScope(s.settingsSearch, { ...(open ? { machineId: open } : {}), list: "1" }) }));
          }}
        />
      );
      break;
    }
    case SETTINGS_DEVICES_PATH:
      page = <DevicesSettingsMain onOpenFleetControlCenter={() => navigateSettings(SETTINGS_FLEET_PATH)} />;
      break;
  }

  const controlHubTab = controlTabForPath(activeSettingsPath);
  if (controlHubTab !== null) {
    page = (
      <ControlSettingsHub
        activeTab={controlHubTab}
        onSelectTab={(tab) => navigateSettings(controlPathForTab(tab))}
      >
        {page}
      </ControlSettingsHub>
    );
  } else {
    page = (
      <div
        key={activeSettingsPath}
        data-settings-route-view={activeSettingsPath}
        style={{
          display: "flex",
          flex: "1 1 0%",
          flexDirection: "column",
          minHeight: 0,
          minWidth: 0,
          height: "100%",
        }}
      >
        {page}
      </div>
    );
  }

  return (
    <P.Frame
      top={top}
      rail={rail}
      sidebar={settingsSidebar}
      main={
        <RootErrorBoundary key={recoveryRoute} route={recoveryRoute}>
          <Suspense fallback={<RouteSuspenseFallback />}>
            <SettingsScopeProvider
              pathname={activeSettingsPath}
              tab={resolved.kind === "settings" ? resolved.tab : undefined}
              selectedMachineId={selectedScopeMachineId}
              onSelectMachine={onSelectScopeMachine}
            >
              <SettingsScopeFrame>{page}</SettingsScopeFrame>
            </SettingsScopeProvider>
            <LazyRouteLoaded route={recoveryRoute} />
          </Suspense>
        </RootErrorBoundary>
      }
    />
  );
}
