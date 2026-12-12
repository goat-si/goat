// Unified 4-group · 13-page Settings router with permanent legacy redirects, ?scopeMachine= preservation,
// first-class Fleet / Machines / Devices pages inside Settings, and universal returnContext wiring (IA-RULE-02/03/04).
// The lazy English strings this screen names (src/i18n/groups, P14-4b): registered before any of its modules render.
import "../i18n/groups/settings.ts";
import "../i18n/groups/bot.ts";
import "../i18n/groups/devices.ts";
import "../i18n/groups/help.ts";
import { Suspense, useEffect, type ReactNode } from "react";
import * as P from "../paper/parts.tsx";
import { TopBarTitle } from "../shell/TopBar.tsx";
import type { BotRowData } from "../host/store.ts";
import type { ThreadCard } from "../host/wire.ts";
import { buildReturnPatch, resetRailPrefs, type SettingsReturnContext, type UiState, type UiStore } from "../ui-state/uiState.ts";
import { useWebLocale, useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { SkillsMcpSettingsScreen, V1Boundary, targetNewThreadMachine } from "../surfaces.ts";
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
import { GeneralSettingsMain } from "./GeneralSettingsPage.tsx";
import { AccountSettingsMain } from "./AccountSettingsPage.tsx";
import { AppearanceSettingsMain } from "./AppearanceSettingsPage.tsx";
import { BrowserSettingsMain } from "./BrowserSettingsPage.tsx";
import { ComputerUseSettingsMain } from "./ComputerUseSettingsPage.tsx";
import { ProvidersSettingsMain } from "./ProvidersSettingsPage.tsx";
import { BotsChannelsSettingsMain } from "./BotsChannelsSettingsPage.tsx";
import { ProjectsGitSettingsMain } from "./ProjectsGitSettingsPage.tsx";
import { MemoryStorageSettingsMain } from "./MemoryStorageSettingsPage.tsx";
import { SecuritySystemSettingsMain, VaultSecretsPage } from "./SecuritySystemSettingsPage.tsx";
import { FleetSettingsMain } from "./FleetSettingsPage.tsx";
import { MachinesSettingsMain } from "./MachinesSettingsPage.tsx";
import { resolveLiveFleetHubCallbacks } from "../fleet/fleetControlClient.ts";
import { DevicesSettingsMain } from "./DevicesSettingsPage.tsx";
import { parseMachinesSubpage } from "./machines/MachinesSubpages.tsx";
import { SettingsScopeProvider } from "./settingsScope.tsx";
import { LazyRouteLoaded, RootErrorBoundary } from "../components/RootErrorBoundary.tsx";
import { RouteSuspenseFallback } from "../components/RouteSuspenseFallback.tsx";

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
          onSelectBot={(id) =>
            setUi((s) => ({
              settingsSearch: withPreservedScope(s.settingsSearch, id ? { botId: id } : {}),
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
            backgroundColor: "var(--background)",
            display: "flex",
            flex: "1 1 0%",
            flexDirection: "column",
            minWidth: 0,
            overflow: "auto",
            paddingBlock: 28,
          }}
        >
          <SkillsMcpSettingsScreen />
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
            targetNewThreadMachine(machine);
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
              selectedMachineId={selectedScopeMachineId}
              onSelectMachine={onSelectScopeMachine}
            >
              {page}
            </SettingsScopeProvider>
            <LazyRouteLoaded route={recoveryRoute} />
          </Suspense>
        </RootErrorBoundary>
      }
    />
  );
}
