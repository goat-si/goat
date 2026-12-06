// Settings › Security & System (System group): strict 720px single-column surface uniting
// #secrets, #os-permissions (consolidated macOS/Windows/Linux permissions), #developer, and #about.
import { useState } from "react";
import { useWebT } from "../i18n/index.ts";
import { MUTED, text } from "../providers/ui.tsx";
import { AboutSettingsMain } from "./AboutSettingsPage.tsx";
import { DeveloperSettingsMain } from "./DeveloperSettingsPage.tsx";
import { PermissionsSettingsMain, permissionsAvailable } from "./PermissionsPage.tsx";
import { SecretsSettingsMain } from "./SecretsSettingsPage.tsx";
import type { SecuritySystemTab } from "./SettingsMode.tsx";
import { SETTINGS_SINGLE_COLUMN_MAX_WIDTH, SettingsSegmentTabs } from "./SettingsPageShell.tsx";
import { CARD_STYLE } from "./projects/styles.tsx";

export interface SecuritySystemSettingsMainProps {
  readonly tab?: SecuritySystemTab | undefined;
  readonly onSelectTab?: ((tab: SecuritySystemTab) => void) | undefined;
  readonly onOpenComputerUse?: (() => void) | undefined;
}

export function SecuritySystemSettingsMain({
  tab,
  onSelectTab,
  onOpenComputerUse,
}: SecuritySystemSettingsMainProps = {}) {
  const webT = useWebT();
  const [localTab, setLocalTab] = useState<SecuritySystemTab>(tab ?? "secrets");
  const activeTab: SecuritySystemTab = tab ?? localTab;
  const osPermissionsSupported = permissionsAvailable();

  const handleSelectTab = (next: SecuritySystemTab) => {
    setLocalTab(next);
    onSelectTab?.(next);
  };

  return (
    <div
      data-settings-page="security-system"
      data-security-system-tab={activeTab}
      style={{
        backgroundColor: "var(--goat2-canvas, #FFFFFF)",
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
          dataGroup="security-system"
          ariaLabel={webT("settings.section.securitySystem")}
          activeId={activeTab}
          onSelect={handleSelectTab}
          tabs={[
            { id: "secrets", label: webT("settings.section.secrets") },
            { id: "os-permissions", label: webT("settings.securitySystem.osPermissionsTitle") },
            { id: "developer", label: webT("settings.section.developer") },
            { id: "about", label: webT("settings.section.about") },
          ]}
        />
      </div>

      {activeTab === "os-permissions" ? (
        <div id="os-permissions" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
          {osPermissionsSupported ? (
            <PermissionsSettingsMain {...(onOpenComputerUse ? { onOpenComputerUse } : {})} />
          ) : (
            <div
              style={{
                boxSizing: "border-box",
                marginInline: "auto",
                maxWidth: SETTINGS_SINGLE_COLUMN_MAX_WIDTH,
                padding: "24px 28px 48px",
                width: "100%",
              }}
            >
              <div data-os-permissions-unavailable="" style={CARD_STYLE}>
                <span style={text(13, MUTED)}>{webT("settings.securitySystem.osPermissionsUnavailable")}</span>
              </div>
            </div>
          )}
        </div>
      ) : activeTab === "developer" ? (
        <div id="developer" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
          <DeveloperSettingsMain />
        </div>
      ) : activeTab === "about" ? (
        <div id="about" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
          <AboutSettingsMain />
        </div>
      ) : (
        <div id="secrets" style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0 }}>
          <SecretsSettingsMain />
        </div>
      )}
    </div>
  );
}
