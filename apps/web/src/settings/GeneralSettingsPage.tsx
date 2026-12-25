// Settings › General (App group): single-column 720px surface with segmented tabs for
// General (#general), Notifications (#notifications), and Shortcuts (#shortcuts incl. Voice & Snapshots).
// Duplicate in-page search bar removed (SettingsNav `/` search is canonical).
import { useEffect, useState, type ReactNode } from "react";
import { GeneralSettingsScreen, V1Boundary } from "../surfaces.ts";
import {
  V1SettingsButton,
  V1SettingsRow,
  V1SettingsSection,
  V1SettingsSwitch,
  scrollToSettingsTarget,
} from "../surfaces.settings.ts";
import { openWelcomeReplay } from "../onboarding/identityEditorStore.ts";
import { useWebT } from "../i18n/index.ts";
import { describedMachineKind } from "../i18n/machine.ts";
import {
  isMenuBarResidencySupported,
  setMenuBarResidencyEnabled,
  useMenuBarResidencyEnabled,
} from "../onboarding/residencyStore.ts";
import {
  SETTINGS_GENERAL_PATH,
  type GeneralSettingsTab,
} from "./SettingsMode.tsx";
import type { SettingsPagePath } from "./settingsSearch.ts";
import { GeneralBrowserSection } from "./general/GeneralBrowserSection.tsx";
import { GeneralDevImportSection } from "./general/GeneralDevImportSection.tsx";
import { GeneralDiffSection } from "./general/GeneralDiffSection.tsx";
import { GeneralDisplayReadingSection } from "./general/GeneralDisplayReadingSection.tsx";
import { GeneralRelatedLinksSection } from "./general/GeneralRelatedLinksSection.tsx";
import { GlobalInstructionsCard } from "./general/GlobalInstructionsCard.tsx";
import { GeneralSideChatConfirmRow } from "./general/GeneralSideChatConfirmRow.tsx";
import { GeneralScreenSharingSection } from "./general/GeneralScreenSharingSection.tsx";
import { GeneralSidebarSection } from "./general/GeneralSidebarSection.tsx";
import { SetupChecklistSection } from "./onboarding/SetupChecklistSection.tsx";
import { NotificationsSettingsMain } from "./NotificationsPage.tsx";
import { ShortcutsSettingsMain } from "./ShortcutsSettingsPage.tsx";
import { VoiceSettingsMain } from "./VoiceSettingsPage.tsx";
import { SnapShotSettingsMain } from "./SnapShotSettingsPage.tsx";
import { SettingsSegmentTabs, SETTINGS_SINGLE_COLUMN_MAX_WIDTH } from "./SettingsPageShell.tsx";
import { useSettingsV1Location } from "./useSettingsV1Location.ts";

export { SETTINGS_GENERAL_PATH };

export interface GeneralSettingsMainProps {
  readonly tab?: GeneralSettingsTab | undefined;
  readonly onSelectTab?: ((tab: GeneralSettingsTab) => void) | undefined;
  readonly hash?: string | undefined;
  readonly railCustomized?: boolean | undefined;
  readonly onResetRail?: (() => void) | undefined;
  readonly onOpenSettings?: ((path: SettingsPagePath, hash?: string) => void) | undefined;
  readonly showMenuBarResidency?: boolean | undefined;
  readonly renderModelPicker?: (props: {
    readonly selection: {
      readonly instanceId: string;
      readonly model: string;
      readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> | null;
    };
    readonly disabled: boolean;
    readonly onChange: (next: {
      readonly instanceId: string;
      readonly model: string;
      readonly options?: ReadonlyArray<{ readonly id: string; readonly value: string | boolean }> | null;
    }) => void;
  }) => ReactNode;
}

function GeneralMenuBarResidencySection() {
  const webT = useWebT();
  const residencyEnabled = useMenuBarResidencyEnabled();
  // macOS keeps GOAT in the menu bar; Windows and Linux keep it in the system tray.
  const tray = describedMachineKind() !== "mac";
  const title = webT(tray ? "settings.general.residencyTitleTray" : "settings.general.residencyTitle");

  return (
    <V1SettingsSection
      id="menu-bar-residency"
      title={webT(tray ? "settings.general.residencySectionTitleTray" : "settings.general.residencySectionTitle")}
    >
      <V1SettingsRow
        id="menu-bar-residency-toggle"
        title={title}
        description={webT(tray ? "settings.general.residencyDescriptionTray" : "settings.general.residencyDescription")}
        control={
          <V1SettingsSwitch
            checked={residencyEnabled}
            ariaLabel={title}
            onCheckedChange={(checked) => setMenuBarResidencyEnabled(checked)}
          />
        }
      />
    </V1SettingsSection>
  );
}

function tabFromHash(hash?: string): GeneralSettingsTab | null {
  const clean = hash?.startsWith("#") ? hash.slice(1) : (hash ?? "");
  if (clean === "notifications" || clean === "thread-notifications") return "notifications";
  if (clean === "shortcuts" || clean === "keybindings" || clean === "voice" || clean === "snapshots" || clean === "snap-shot") {
    return "shortcuts";
  }
  return null;
}

export function GeneralSettingsMain({
  tab,
  onSelectTab,
  hash,
  railCustomized = false,
  onResetRail,
  onOpenSettings,
  showMenuBarResidency = isMenuBarResidencySupported(),
  renderModelPicker,
}: GeneralSettingsMainProps = {}) {
  const webT = useWebT();
  const [localTab, setLocalTab] = useState<GeneralSettingsTab>(() => tab ?? tabFromHash(hash) ?? "general");
  const activeTab: GeneralSettingsTab = tab ?? localTab;

  const handleSelectTab = (next: GeneralSettingsTab) => {
    setLocalTab(next);
    onSelectTab?.(next);
  };

  useSettingsV1Location(SETTINGS_GENERAL_PATH, hash);
  const section = activeTab === "shortcuts" ? (hash ?? "").replace(/^#/, "") : "";
  // oxlint-disable-next-line goat/react-effect-budget -- an address that names a section below the shortcuts opens there
  useEffect(() => {
    if (section === "voice" || section === "snapshots") scrollToSettingsTarget(section, { highlight: false });
  }, [section]);

  return (
    <div
      data-settings-page="general"
      data-general-tab={activeTab}
      style={{
        display: "flex",
        flex: "1 1 0%",
        flexDirection: "column",
        minHeight: 0,
        minWidth: 0,
        overflow: "auto",
      }}
    >
      <div
        style={{
          boxSizing: "border-box",
          marginInline: "auto",
          maxWidth: SETTINGS_SINGLE_COLUMN_MAX_WIDTH,
          padding: "20px 28px 0",
          width: "100%",
        }}
      >
        <SettingsSegmentTabs
          dataGroup="general"
          ariaLabel={webT("settings.section.general")}
          activeId={activeTab}
          onSelect={handleSelectTab}
          tabs={[
            { id: "general", label: webT("settings.section.general") },
            { id: "notifications", label: webT("settings.section.notifications") },
            { id: "shortcuts", label: webT("settings.section.shortcuts") },
          ]}
        />
      </div>

      {activeTab === "notifications" ? (
        <div
          key="notifications"
          id="notifications"
          data-settings-tab-panel="notifications"
          style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}
        >
          <NotificationsSettingsMain />
        </div>
      ) : activeTab === "shortcuts" ? (
        <div
          key="shortcuts"
          id="shortcuts"
          data-settings-tab-panel="shortcuts"
          style={{
            display: "flex",
            flex: "1 1 0%",
            flexDirection: "column",
            gap: 24,
            minWidth: 0,
          }}
        >
          <section id="keybindings" style={{ display: "flex", flexDirection: "column", minWidth: 0 }}>
            <ShortcutsSettingsMain hash={hash} />
          </section>
          <section id="voice" style={{ display: "flex", flexDirection: "column", minWidth: 0 }}>
            <VoiceSettingsMain embedded />
          </section>
          <section id="snapshots" style={{ display: "flex", flexDirection: "column", minWidth: 0 }}>
            <SnapShotSettingsMain embedded />
          </section>
        </div>
      ) : (
        <V1Boundary
          key="general"
          data-settings-tab-panel="general"
          style={{
            display: "flex",
            flex: "1 1 0%",
            flexDirection: "column",
            minHeight: 0,
            minWidth: 0,
          }}
        >
          <GeneralSettingsScreen
            {...(renderModelPicker ? { renderModelPicker } : {})}
            afterGeneralSlot={
              <>
                <SetupChecklistSection onOpenSettings={onOpenSettings} />
                <GlobalInstructionsCard onOpenSettings={onOpenSettings} />
                <V1SettingsSection id="welcome" title={webT("welcome.flow.dialog")}>
                  <V1SettingsRow
                    id="welcome-replay"
                    title={webT("welcome.flow.dialog")}
                    description={webT("welcome.flow.greeting")}
                    control={
                      <V1SettingsButton variant="outline" size="sm" onClick={openWelcomeReplay}>
                        {webT("welcome.flow.replay")}
                      </V1SettingsButton>
                    }
                  />
                </V1SettingsSection>
                <GeneralDevImportSection />
                {showMenuBarResidency ? <GeneralMenuBarResidencySection /> : null}
                <GeneralScreenSharingSection />
                <GeneralDisplayReadingSection />
                <GeneralDiffSection />
                <GeneralSidebarSection railCustomized={railCustomized} onResetRail={onResetRail} />
                <GeneralBrowserSection />
              </>
            }
            confirmationsExtraRows={<GeneralSideChatConfirmRow />}
            afterConfirmationsSlot={<GeneralRelatedLinksSection onOpenSettings={onOpenSettings} />}
          />
        </V1Boundary>
      )}
    </div>
  );
}
