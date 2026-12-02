// Lazy-loaded Settings route bundle: holds SettingsNav, ProvidersMode, BotSettings, and all 18 settings pages
// so none of them or their lifted @v1/surfaces/settings screens enter the cold boot entry chunk.
import type { ReactNode } from "react";
import { V1Boundary } from "@v1/surfaces";
import { SkillsMcpSettingsScreen } from "@v1/surfaces/settings";
import * as P from "../paper/parts.tsx";
import { TopBarTitle } from "../shell/TopBar.tsx";
import { useHostSelector } from "../host/HostProvider.tsx";
import type { BotRowData } from "../host/store.ts";
import type { ThreadCard } from "../host/wire.ts";
import { resetRailPrefs, type UiState, type UiStore } from "../ui-state/uiState.ts";
import { DEFAULT_SELECTION, useBotModelChange } from "../providers/ModelChip.tsx";
import { ProvidersMode } from "../providers/ProvidersMode.tsx";
import { BotSettingsMain } from "../providers/BotSettings.tsx";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import {
  SETTINGS_ABOUT_PATH,
  SETTINGS_ACCOUNT_PATH,
  SETTINGS_APPEARANCE_PATH,
  SETTINGS_ARCHIVED_PATH,
  SETTINGS_CHANNELS_PATH,
  SETTINGS_COMPUTER_USE_PATH,
  SETTINGS_DEVELOPER_PATH,
  SETTINGS_GENERAL_PATH,
  SETTINGS_GOAT_BOT_PATH,
  SETTINGS_INTEGRATIONS_PATH,
  SETTINGS_KEYBINDINGS_PATH,
  SETTINGS_MACHINES_PATH,
  SETTINGS_MEMORY_PATH,
  SETTINGS_NOTIFICATIONS_PATH,
  SETTINGS_PERMISSIONS_PATH,
  SETTINGS_PROJECTS_PATH,
  SETTINGS_PROVIDERS_PATH,
  SETTINGS_ROUTINES_PATH,
  SETTINGS_SECRETS_PATH,
  SETTINGS_SOURCE_CONTROL_PATH,
  SETTINGS_STORAGE_PATH,
} from "./SettingsMode.tsx";
import { SettingsNav, settingsSection, settingsSectionDisplayLabel } from "./SettingsNav.tsx";
import { ProjectsSettingsMain } from "./ProjectsSettingsPage.tsx";
import { SourceControlSettingsMain } from "./SourceControlSettingsPage.tsx";
import { ChannelsSettingsMain } from "./ChannelsSettingsPage.tsx";
import { SecretsSettingsMain } from "./SecretsSettingsPage.tsx";
import { RoutinesGlobalSettingsMain } from "./RoutinesSettingsPage.tsx";
import { PlannedSettingsPage } from "./PlannedSettingsPage.tsx";
import { GeneralSettingsMain } from "./GeneralSettingsPage.tsx";
import { AccountSettingsMain } from "./AccountSettingsPage.tsx";
import { AppearanceSettingsMain } from "./AppearanceSettingsPage.tsx";
import { ComputerUseSettingsMain } from "./ComputerUseSettingsPage.tsx";
import { DeveloperSettingsMain } from "./DeveloperSettingsPage.tsx";
import { NotificationsSettingsMain } from "./NotificationsPage.tsx";
import { ShortcutsSettingsMain } from "./ShortcutsSettingsPage.tsx";
import { StorageSettingsMain } from "./StorageSettingsPage.tsx";
import { MemorySettingsMain } from "./MemorySettingsPage.tsx";
import { AboutSettingsMain } from "./AboutSettingsPage.tsx";
import { MachinesSettingsMain } from "./MachinesSettingsPage.tsx";
import { ArchivedThreadsMain } from "./ArchivedThreadsPage.tsx";
import { PermissionsSettingsMain, permissionsAvailable } from "./PermissionsPage.tsx";

/** Settings > GOAT Bot: the bot's model (board 1QYE-2), wired through update_bot across any enabled provider. */
function BotSettingsPage({ bot }: { readonly bot: BotRowData | null }) {
  const webT = useWebT();
  const profileSelection = useHostSelector(
    (s) => (bot ? s.state.bots[bot.botId]?.defaultModelSelection : undefined),
    Object.is,
  );
  const { change, error, selection, applying } = useBotModelChange(
    bot?.botId ?? null,
    bot?.threadId ?? null,
    bot?.card?.engine.modelSelection ?? profileSelection,
  );
  if (!bot) {
    return (
      <div
        style={{
          padding: 32,
          color: "var(--goat2-muted, #5D5D5D)",
          fontFamily: '"SF Pro", system-ui, sans-serif',
          fontSize: 13,
        }}
      >
        {webT("app.loadingBots")}
      </div>
    );
  }
  return (
    <BotSettingsMain
      name={bot.name}
      purpose={bot.purpose || null}
      selection={selection ?? DEFAULT_SELECTION}
      onChange={change}
      error={error}
      applying={applying}
    />
  );
}

export interface SettingsRouteContentProps {
  readonly ui: UiState;
  readonly setUi: UiStore["set"];
  readonly rail: ReactNode;
  readonly renderTopBar: (title: ReactNode) => ReactNode;
  readonly sidebarOpen: boolean;
  readonly sidebarOverlayOpen: boolean;
  readonly closeSidebarOverlay: () => void;
  readonly wrapSidebar: (content: ReactNode) => ReactNode;
  readonly settingsHash: string;
  readonly setSettingsHash: (hash: string) => void;
  readonly railCustomized: boolean;
  readonly rows: ReadonlyArray<BotRowData>;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly settingsBot: BotRowData | null;
}

export function SettingsRouteContent({
  ui,
  setUi,
  rail,
  renderTopBar,
  sidebarOpen,
  sidebarOverlayOpen,
  closeSidebarOverlay,
  wrapSidebar,
  settingsHash,
  setSettingsHash,
  railCustomized,
  rows,
  cards,
  settingsBot,
}: SettingsRouteContentProps) {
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
      onOpen={(path) => {
        setUi({ settingsPath: path, settingsSearch: {} });
        if (sidebarOverlayOpen) closeSidebarOverlay();
      }}
    />
  );
  const settingsSidebar = sidebarOpen ? wrapSidebar(settingsNav) : null;

  if (ui.settingsPath === SETTINGS_GOAT_BOT_PATH) {
    return <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<BotSettingsPage bot={settingsBot} />} />;
  }
  if (ui.settingsPath === SETTINGS_GENERAL_PATH) {
    return (
      <P.Frame
        top={top}
        rail={rail}
        sidebar={settingsSidebar}
        main={
          <GeneralSettingsMain
            hash={settingsHash}
            railCustomized={railCustomized}
            onResetRail={() => setUi(resetRailPrefs())}
            onOpenSettings={(path, hash) => {
              setSettingsHash(hash ?? "");
              setUi({ settingsPath: path, settingsSearch: {} });
            }}
          />
        }
      />
    );
  }
  if (ui.settingsPath === SETTINGS_ACCOUNT_PATH) {
    return (
      <P.Frame
        top={top}
        rail={rail}
        sidebar={settingsSidebar}
        main={
          <AccountSettingsMain
            onOpenMachines={() => setUi({ settingsPath: SETTINGS_MACHINES_PATH, settingsSearch: {} })}
          />
        }
      />
    );
  }
  if (ui.settingsPath === SETTINGS_APPEARANCE_PATH) {
    return <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<AppearanceSettingsMain />} />;
  }
  if (ui.settingsPath === SETTINGS_COMPUTER_USE_PATH) {
    return (
      <P.Frame
        top={top}
        rail={rail}
        sidebar={settingsSidebar}
        main={
          <ComputerUseSettingsMain
            onOpenPermissions={() => setUi({ settingsPath: SETTINGS_PERMISSIONS_PATH, settingsSearch: {} })}
            onOpenThread={(threadId) => {
              const bot = rows.find((r) => r.threadId === threadId);
              const card = cards[threadId];
              const botId = bot?.botId ?? (card?.kind === "bot" ? card.botId : null);
              setUi(botId ? { mode: "bots", botId, panelThreadId: null } : { mode: "threads", threadId });
            }}
          />
        }
      />
    );
  }
  if (ui.settingsPath === SETTINGS_INTEGRATIONS_PATH) {
    return (
      <P.Frame
        top={top}
        rail={rail}
        sidebar={settingsSidebar}
        main={
          <V1Boundary
            data-settings-page="integrations"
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
        }
      />
    );
  }
  if (ui.settingsPath === SETTINGS_PERMISSIONS_PATH && permissionsAvailable()) {
    return (
      <P.Frame
        top={top}
        rail={rail}
        sidebar={settingsSidebar}
        main={
          <PermissionsSettingsMain
            onOpenComputerUse={() => setUi({ settingsPath: SETTINGS_COMPUTER_USE_PATH, settingsSearch: {} })}
          />
        }
      />
    );
  }
  if (ui.settingsPath === SETTINGS_NOTIFICATIONS_PATH) {
    return <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<NotificationsSettingsMain />} />;
  }
  if (ui.settingsPath === SETTINGS_KEYBINDINGS_PATH) {
    return <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<ShortcutsSettingsMain hash={settingsHash} />} />;
  }
  if (ui.settingsPath === SETTINGS_ABOUT_PATH) {
    return <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<AboutSettingsMain />} />;
  }
  if (ui.settingsPath === SETTINGS_MACHINES_PATH) {
    return (
      <P.Frame
        top={top}
        rail={rail}
        sidebar={settingsSidebar}
        main={
          <MachinesSettingsMain
            machineId={ui.settingsSearch?.machine ?? null}
            hash={settingsHash}
            subpage={
              ui.settingsSearch?.subpage === "home" || ui.settingsSearch?.subpage === "relay"
                ? ui.settingsSearch.subpage
                : undefined
            }
            onSelect={(machine) => {
              setSettingsHash("");
              setUi({ settingsSearch: { machine } });
            }}
            onSubpageChange={(subpage) => {
              setSettingsHash(subpage ? `#${subpage}` : "");
              setUi((s) => {
                const nextSearch: Record<string, string> = {};
                if (s.settingsSearch?.machine) nextSearch.machine = s.settingsSearch.machine;
                if (subpage) nextSearch.subpage = subpage;
                return { settingsSearch: nextSearch };
              });
            }}
          />
        }
      />
    );
  }
  if (ui.settingsPath === SETTINGS_SOURCE_CONTROL_PATH) {
    return <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<SourceControlSettingsMain />} />;
  }
  if (ui.settingsPath === SETTINGS_CHANNELS_PATH) {
    return <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<ChannelsSettingsMain />} />;
  }
  if (ui.settingsPath === SETTINGS_ROUTINES_PATH) {
    return (
      <P.Frame
        top={top}
        rail={rail}
        sidebar={settingsSidebar}
        main={<RoutinesGlobalSettingsMain onOpenRoutines={() => setUi({ mode: "routines" })} />}
      />
    );
  }
  if (ui.settingsPath === SETTINGS_SECRETS_PATH) {
    return <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<SecretsSettingsMain />} />;
  }
  if (ui.settingsPath === SETTINGS_ARCHIVED_PATH) {
    return (
      <P.Frame
        top={top}
        rail={rail}
        sidebar={settingsSidebar}
        main={
          <ArchivedThreadsMain
            onDeleted={(threadId) => setUi((s) => (s.threadId === threadId ? { threadId: null } : {}))}
          />
        }
      />
    );
  }
  if (ui.settingsPath === SETTINGS_PROJECTS_PATH) {
    return (
      <P.Frame
        top={top}
        rail={rail}
        sidebar={settingsSidebar}
        main={
          <ProjectsSettingsMain
            projectId={ui.settingsSearch?.projectId ?? null}
            onSelect={(projectId) => setUi({ settingsSearch: { projectId } })}
          />
        }
      />
    );
  }
  if (ui.settingsPath === SETTINGS_STORAGE_PATH) {
    return <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<StorageSettingsMain hash={settingsHash} />} />;
  }
  if (ui.settingsPath === SETTINGS_MEMORY_PATH) {
    return (
      <P.Frame
        top={top}
        rail={rail}
        sidebar={settingsSidebar}
        main={<MemorySettingsMain onOpenThread={(threadId) => setUi({ mode: "threads", threadId })} />}
      />
    );
  }
  if (ui.settingsPath === SETTINGS_DEVELOPER_PATH) {
    return <P.Frame top={top} rail={rail} sidebar={settingsSidebar} main={<DeveloperSettingsMain />} />;
  }
  if ((ui.settingsPath ?? SETTINGS_PROVIDERS_PATH) === SETTINGS_PROVIDERS_PATH) {
    return <ProvidersMode ui={ui} setUi={setUi} top={top} rail={rail} nav={settingsNav} sidebar={settingsSidebar} />;
  }
  return (
    <P.Frame
      top={top}
      rail={rail}
      sidebar={settingsSidebar}
      main={
        <PlannedSettingsPage
          label={
            activeSettingsSection
              ? settingsSectionDisplayLabel(activeSettingsSection, locale, webT)
              : webT("nav.settings")
          }
        />
      }
    />
  );
}

export default SettingsRouteContent;
