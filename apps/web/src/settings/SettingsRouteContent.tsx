import type { ReactNode } from "react";
import * as P from "../paper/parts.tsx";
import { TopBarTitle } from "../shell/TopBar.tsx";
import { useHostSelector } from "../host/HostProvider.tsx";
import type { BotRowData } from "../host/store.ts";
import type { ThreadCard } from "../host/wire.ts";
import { resetRailPrefs, type UiState, type UiStore } from "../ui-state/uiState.ts";
import { DEFAULT_SELECTION, useBotModelChange } from "../providers/ModelChip.tsx";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { SkillsMcpSettingsScreen, V1Boundary } from "@v1/surfaces";
import { PermissionsSettingsMain, SETTINGS_PERMISSIONS_PATH, permissionsAvailable } from "./PermissionsPage.tsx";
import { SETTINGS_ARCHIVED_PATH, SETTINGS_CHANNELS_PATH, SETTINGS_GENERAL_PATH, SETTINGS_GOAT_BOT_PATH, SETTINGS_INTEGRATIONS_PATH, SETTINGS_PROVIDERS_PATH, SETTINGS_PROJECTS_PATH, SETTINGS_ROUTINES_PATH, SETTINGS_SECRETS_PATH, SETTINGS_SOURCE_CONTROL_PATH } from "./SettingsMode.tsx";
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
import { ProvidersMode } from "../providers/ProvidersMode.tsx";
import { BotSettingsMain } from "../providers/BotSettings.tsx";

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

export function SettingsRouteContent({ ui, setUi, rail, renderTopBar, responsiveSidebar, wrapFrameSidebar, settingsHash, setSettingsHash, railCustomized, rows, cards, settingsBot, memoryReviewPending }: {
  ui: UiState; setUi: UiStore["set"]; rail: ReactNode;
  renderTopBar: (title: ReactNode) => ReactNode;
  responsiveSidebar: { effectiveOpen: boolean; overlayOpen: boolean; closeOverlay: () => void };
  wrapFrameSidebar: (content: ReactNode) => ReactNode;
  settingsHash: string; setSettingsHash: (hash: string) => void; railCustomized: boolean;
  rows: BotRowData[]; cards: Record<string, ThreadCard>; settingsBot: BotRowData | null;
  memoryReviewPending: boolean;
}) {
  const locale = useWebLocale();
  const webT = useWebT();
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
        memoryReviewPending={memoryReviewPending}
        onOpen={(path) => {
          setUi({ settingsPath: path, settingsSearch: {} });
          if (responsiveSidebar.overlayOpen) responsiveSidebar.closeOverlay();
        }}
      />
    );
    const settingsSidebar = responsiveSidebar.effectiveOpen ? wrapFrameSidebar(settingsNav) : null;
    return (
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
              const card = cards[threadId];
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
}
