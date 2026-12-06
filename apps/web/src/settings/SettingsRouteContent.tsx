import { Suspense, type ReactNode } from "react";
import * as P from "../paper/parts.tsx";
import { TopBarTitle } from "../shell/TopBar.tsx";
import type { BotRowData } from "../host/store.ts";
import type { ThreadCard } from "../host/wire.ts";
import { resetRailPrefs, type UiState, type UiStore } from "../ui-state/uiState.ts";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { SkillsMcpSettingsScreen, V1Boundary } from "@v1/surfaces";
import { PermissionsSettingsMain, SETTINGS_PERMISSIONS_PATH, permissionsAvailable } from "./PermissionsPage.tsx";
import { SETTINGS_ARCHIVED_PATH, SETTINGS_CHANNELS_PATH, SETTINGS_DEVICES_PATH, SETTINGS_GENERAL_PATH, SETTINGS_GOAT_BOT_PATH, SETTINGS_INTEGRATIONS_PATH, SETTINGS_PROVIDERS_PATH, SETTINGS_PROJECTS_PATH, SETTINGS_ROUTINES_PATH, SETTINGS_SECRETS_PATH, SETTINGS_SOURCE_CONTROL_PATH } from "./SettingsMode.tsx";
import { ProjectsSettingsMain } from "./ProjectsSettingsPage.tsx";
import { SourceControlSettingsMain } from "./SourceControlSettingsPage.tsx";
import { ChannelsSettingsMain } from "./ChannelsSettingsPage.tsx";
import { SecretsSettingsMain } from "./SecretsSettingsPage.tsx";
import { RoutinesGlobalSettingsMain } from "./RoutinesSettingsPage.tsx";
import { SettingsNav, settingsSection, settingsSectionDisplayLabel } from "./SettingsNav.tsx";
import { PlannedSettingsPage } from "./PlannedSettingsPage.tsx";
import { GeneralSettingsMain } from "./GeneralSettingsPage.tsx";
import { AccountSettingsMain, SETTINGS_ACCOUNT_PATH } from "./AccountSettingsPage.tsx";
import { AppearanceSettingsMain, SETTINGS_APPEARANCE_PATH } from "./AppearanceSettingsPage.tsx";
import { ComputerUseSettingsMain, SETTINGS_COMPUTER_USE_PATH } from "./ComputerUseSettingsPage.tsx";
import { DevicesSettingsMain } from "./DevicesSettingsPage.tsx";
import { DeveloperSettingsMain, SETTINGS_DEVELOPER_PATH } from "./DeveloperSettingsPage.tsx";
import { NotificationsSettingsMain, SETTINGS_NOTIFICATIONS_PATH } from "./NotificationsPage.tsx";
import { SETTINGS_VOICE_PATH, VoiceSettingsMain } from "./VoiceSettingsPage.tsx";
import { SETTINGS_KEYBINDINGS_PATH, ShortcutsSettingsMain } from "./ShortcutsSettingsPage.tsx";
import { SETTINGS_STORAGE_PATH, StorageSettingsMain } from "./StorageSettingsPage.tsx";
import { MemorySettingsMain, SETTINGS_MEMORY_PATH } from "./MemorySettingsPage.tsx";
import { SETTINGS_SNAP_SHOT_PATH, SnapShotSettingsMain } from "./SnapShotSettingsPage.tsx";

import { AboutSettingsMain, SETTINGS_ABOUT_PATH } from "./AboutSettingsPage.tsx";
import { MachinesSettingsMain, SETTINGS_MACHINES_PATH } from "./MachinesSettingsPage.tsx";
import { ArchivedThreadsMain } from "./ArchivedThreadsPage.tsx";
import { ProvidersContent } from "../providers/ProvidersMode.tsx";
import { SettingsScopeProvider } from "./settingsScope.tsx";
import { LazyRouteLoaded, RootErrorBoundary } from "../components/RootErrorBoundary.tsx";
import { RouteSuspenseFallback } from "../components/RouteSuspenseFallback.tsx";

function SettingsPage({ main }: { main: ReactNode }) { return main; }
import { BotSettingsMain } from "../providers/BotSettings.tsx";

/** Settings > Bots (S2e): the bot picker and its edit cards; the link's ?botId= picks the bot (the main bot otherwise). */
function BotSettingsPage({ botId, setUi }: { botId: string | null; setUi: UiStore["set"] }) {
  return (
    <BotSettingsMain
      botId={botId}
      onSelectBot={(id) => setUi({ settingsSearch: { botId: id } })}
      onOpenSettings={(path) => setUi({ settingsPath: path, settingsSearch: {} })}
      onBotDeleted={(id) => setUi((s) => (s.settingsSearch?.botId === id ? { settingsSearch: {} } : {}))}
    />
  );
}

export function SettingsRouteContent({ ui, setUi, rail, renderTopBar, responsiveSidebar, wrapFrameSidebar, settingsHash, setSettingsHash, railCustomized, rows, cards, memoryReviewPending, recoveryRoute }: {
  ui: UiState; setUi: UiStore["set"]; rail: ReactNode;
  renderTopBar: (title: ReactNode) => ReactNode;
  responsiveSidebar: { effectiveOpen: boolean; overlayOpen: boolean; closeOverlay: () => void };
  wrapFrameSidebar: (content: ReactNode) => ReactNode;
  settingsHash: string; setSettingsHash: (hash: string) => void; railCustomized: boolean;
  rows: BotRowData[]; cards: Record<string, ThreadCard>;
  /** App's bot for this link; the Bots page resolves ?botId= itself (falling back to the main bot). */
  settingsBot: BotRowData | null;
  memoryReviewPending: boolean; recoveryRoute: string;
}) {
  const locale = useWebLocale();
  const webT = useWebT();
    const activeSettingsPath = ui.settingsPath ?? SETTINGS_PROVIDERS_PATH;
    const selectedScopeMachineId = ui.settingsSearch?.scopeMachine ?? null;
    const preservedScopeSearch = (): Record<string, string> =>
      selectedScopeMachineId ? { scopeMachine: selectedScopeMachineId } : {};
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
      : webT("settings.section.providers");
    const top = renderTopBar(
      <TopBarTitle>{webT("settings.topbar.breadcrumb", { section: activeSettingsLabel })}</TopBarTitle>,
    );
    const settingsNav = (
      <SettingsNav
        path={activeSettingsPath}
        memoryReviewPending={memoryReviewPending}
        onOpen={(path) => {
          setUi({ settingsPath: path, settingsSearch: preservedScopeSearch() });
          if (responsiveSidebar.overlayOpen) responsiveSidebar.closeOverlay();
        }}
      />
    );
    const settingsSidebar = responsiveSidebar.effectiveOpen ? wrapFrameSidebar(settingsNav) : null;
    const page = (
      ui.settingsPath === SETTINGS_GOAT_BOT_PATH
        ? <SettingsPage main={<BotSettingsPage botId={ui.settingsSearch?.botId ?? null} setUi={setUi} />} />
        : ui.settingsPath === SETTINGS_GENERAL_PATH
          ? <SettingsPage main={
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
          ? <SettingsPage main={<AccountSettingsMain cloudAuthEnabled={true} onOpenMachines={() => setUi({ settingsPath: SETTINGS_MACHINES_PATH, settingsSearch: {} })} onOpenFleetControlCenter={() => setUi({ mode: "fleet", fleetTab: "table" })} />} />
        : ui.settingsPath === SETTINGS_APPEARANCE_PATH
          ? <SettingsPage main={<AppearanceSettingsMain />} />
        : ui.settingsPath === SETTINGS_COMPUTER_USE_PATH
          ? <SettingsPage main={<ComputerUseSettingsMain onOpenPermissions={() => setUi({ settingsPath: SETTINGS_PERMISSIONS_PATH, settingsSearch: {} })} onOpenThread={(threadId) => {
              const bot = rows.find((r) => r.threadId === threadId);
              const card = cards[threadId];
              const botId = bot?.botId ?? (card?.kind === "bot" ? card.botId : null);
              setUi(botId ? { mode: "bots", botId, panelThreadId: null } : { mode: "threads", threadId });
            }} />} />
        : ui.settingsPath === SETTINGS_DEVICES_PATH
          ? <SettingsPage main={<DevicesSettingsMain onOpenFleetControlCenter={() => setUi({ mode: "fleet", fleetTab: "devices" })} />} />
        : ui.settingsPath === SETTINGS_INTEGRATIONS_PATH
        ? <SettingsPage main={
            <V1Boundary data-settings-page="integrations" style={{ backgroundColor: "var(--background)", display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0, overflow: "auto", paddingBlock: 28 }}>
              <SkillsMcpSettingsScreen />
            </V1Boundary>} />
        : ui.settingsPath === SETTINGS_PERMISSIONS_PATH && permissionsAvailable()
          ? <SettingsPage main={<PermissionsSettingsMain onOpenComputerUse={() => setUi({ settingsPath: SETTINGS_COMPUTER_USE_PATH, settingsSearch: {} })} />} />
        : ui.settingsPath === SETTINGS_NOTIFICATIONS_PATH
          ? <SettingsPage main={<NotificationsSettingsMain />} />
        : ui.settingsPath === SETTINGS_VOICE_PATH
          ? <SettingsPage main={<VoiceSettingsMain />} />
        : ui.settingsPath === SETTINGS_KEYBINDINGS_PATH
          ? <SettingsPage main={<ShortcutsSettingsMain hash={settingsHash} />} />
        : ui.settingsPath === SETTINGS_ABOUT_PATH
          ? <SettingsPage main={<AboutSettingsMain />} />
        : ui.settingsPath === SETTINGS_MACHINES_PATH
          ? <SettingsPage main={<MachinesSettingsMain
                machineId={ui.settingsSearch?.machine ?? null}
                hash={settingsHash}
                subpage={ui.settingsSearch?.subpage === "home" || ui.settingsSearch?.subpage === "relay" ? ui.settingsSearch.subpage : undefined}
                onSelect={(machine) => { setSettingsHash(""); setUi({ settingsSearch: { machine } }); }}
                onOpenFleetControlCenter={() => setUi({ mode: "fleet", fleetTab: "table" })}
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
          ? <SettingsPage main={<SourceControlSettingsMain />} />
        : ui.settingsPath === SETTINGS_CHANNELS_PATH
          ? <SettingsPage main={
              <ChannelsSettingsMain
                channel={ui.settingsSearch?.channel ?? null}
                onOpenChannel={(channel) => setUi({ settingsSearch: channel ? { channel } : {} })}
                availableBots={rows.map((row) => ({ id: row.botId, name: row.name }))}
              />
            } />
        : ui.settingsPath === SETTINGS_ROUTINES_PATH
          ? <SettingsPage main={<RoutinesGlobalSettingsMain onOpenRoutines={() => setUi({ mode: "routines" })} />} />
        : ui.settingsPath === SETTINGS_SECRETS_PATH
          ? <SettingsPage main={<SecretsSettingsMain />} />
        : ui.settingsPath === SETTINGS_ARCHIVED_PATH
          ? <SettingsPage main={<ArchivedThreadsMain onDeleted={(threadId) => setUi((s) => (s.threadId === threadId ? { threadId: null } : {}))} />} />
        : ui.settingsPath === SETTINGS_PROJECTS_PATH
          ? <SettingsPage main={<ProjectsSettingsMain projectId={ui.settingsSearch?.projectId ?? null} onSelect={(projectId) => setUi({ settingsSearch: { projectId } })} />} />
        : ui.settingsPath === SETTINGS_STORAGE_PATH
          ? <SettingsPage main={<StorageSettingsMain hash={settingsHash} />} />
        : ui.settingsPath === SETTINGS_MEMORY_PATH
          ? <SettingsPage main={<MemorySettingsMain onOpenThread={(threadId) => setUi({ mode: "threads", threadId })} />} />
        : ui.settingsPath === SETTINGS_SNAP_SHOT_PATH
          ? <SettingsPage main={<SnapShotSettingsMain />} />
        : ui.settingsPath === SETTINGS_DEVELOPER_PATH
          ? <SettingsPage main={<DeveloperSettingsMain />} />
        : (ui.settingsPath ?? SETTINGS_PROVIDERS_PATH) === SETTINGS_PROVIDERS_PATH
          ? <ProvidersContent ui={ui} setUi={setUi} />
          : <SettingsPage main={<PlannedSettingsPage label={activeSettingsSection ? settingsSectionDisplayLabel(activeSettingsSection, locale, webT) : webT("nav.settings")} />} />
    );
    return <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={
      <RootErrorBoundary key={recoveryRoute} route={recoveryRoute}><Suspense fallback={<RouteSuspenseFallback />}><SettingsScopeProvider pathname={activeSettingsPath} selectedMachineId={selectedScopeMachineId} onSelectMachine={onSelectScopeMachine}>{page}</SettingsScopeProvider><LazyRouteLoaded route={recoveryRoute} /></Suspense></RootErrorBoundary>
    } />;
}
