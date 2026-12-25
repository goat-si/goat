// Unified Settings -> Control 3-Tab Hub (Computer Use | Browser | Phone & Devices).
// Wraps the existing lazy ComputerUseSettingsMain, BrowserSettingsMain, and DevicesSettingsMain
// pages without editing them, preserving #5907's enableComputerScreenCapture toggle, Wave 90-B's
// extension status, ?scopeMachine= preservation, and all 15 canonical Settings IA routes.
import type { ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { INK, MUTED, text } from "../providers/ui.tsx";
import { StatusPill } from "./projects/styles.tsx";
import { useScopedHostSettingsFeed } from "./scopedHostSettings.ts";
import {
  SETTINGS_BROWSER_PATH,
  SETTINGS_COMPUTER_USE_PATH,
  SETTINGS_CONTROL_PATH,
  SETTINGS_DEVICES_PATH,
  type ControlSettingsTab,
} from "./SettingsMode.tsx";
import {
  SETTINGS_SINGLE_COLUMN_MAX_WIDTH,
  SettingsSegmentTabs,
} from "./SettingsPageShell.tsx";

export { SETTINGS_CONTROL_PATH, type ControlSettingsTab };

export function controlTabForPath(path: string): ControlSettingsTab | null {
  if (path === SETTINGS_COMPUTER_USE_PATH) return "computer";
  if (path === SETTINGS_BROWSER_PATH) return "browser";
  if (path === SETTINGS_DEVICES_PATH) return "devices";
  return null;
}

export function controlPathForTab(tab: ControlSettingsTab): string {
  switch (tab) {
    case "computer":
      return SETTINGS_COMPUTER_USE_PATH;
    case "browser":
      return SETTINGS_BROWSER_PATH;
    case "devices":
      return SETTINGS_DEVICES_PATH;
  }
}

export interface ControlSettingsHubProps {
  readonly activeTab: ControlSettingsTab;
  readonly onSelectTab: (tab: ControlSettingsTab) => void;
  readonly children: ReactNode;
}

export function ControlSettingsHub({
  activeTab,
  onSelectTab,
  children,
}: ControlSettingsHubProps) {
  const webT = useWebT();
  const { liveSettings, status: settingsStatus } = useScopedHostSettingsFeed();

  const computerEnabled = liveSettings?.computerUseEnabled ?? false;
  const browserEnabled = liveSettings?.enableAgentBrowserAccess ?? true;
  const hostOffline = settingsStatus === "unavailable";
  // Not answered yet is neither on nor off.
  const settingsLoading = settingsStatus === "loading";

  return (
    <div
      data-settings-control-hub=""
      data-control-tab={activeTab}
      style={{
        display: "flex",
        flex: "1 1 0%",
        flexDirection: "column",
        minHeight: 0,
        minWidth: 0,
        height: "100%",
      }}
    >
      <div
        data-control-hub-header=""
        style={{
          boxSizing: "border-box",
          marginInline: "auto",
          maxWidth: SETTINGS_SINGLE_COLUMN_MAX_WIDTH,
          width: "100%",
          padding: "20px 28px 12px",
          display: "flex",
          flexDirection: "column",
          gap: 12,
          flexShrink: 0,
          borderBottom: "1px solid var(--border-subtle)",
        }}
      >
        <div
          style={{
            display: "flex",
            alignItems: "flex-start",
            justifyContent: "space-between",
            gap: 12,
            flexWrap: "wrap",
          }}
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0 }}>
            <div style={{ ...text(15, INK, 600) }}>{webT("settings.control.title")}</div>
            <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "62ch" }}>
              {webT("settings.control.subtitle")}
            </p>
          </div>
          <div
            data-control-hub-status-pills=""
            style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 12 }}
          >
            <StatusPill
              dot
              tone={hostOffline || settingsLoading ? "muted" : computerEnabled ? "ready" : "muted"}
              label={webT(
                hostOffline
                  ? "settings.control.pill.offline"
                  : settingsLoading
                    ? "settings.computerUse.status.loading"
                  : computerEnabled
                    ? "settings.control.pill.computerOn"
                    : "settings.control.pill.computerOff",
              )}
            />
            <StatusPill
              dot
              tone={hostOffline || settingsLoading ? "muted" : browserEnabled ? "ready" : "muted"}
              label={webT(
                hostOffline
                  ? "settings.control.pill.offline"
                  : settingsLoading
                    ? "settings.computerUse.status.loading"
                  : browserEnabled
                    ? "settings.control.pill.browserOn"
                    : "settings.control.pill.browserOff",
              )}
            />
          </div>
        </div>

        <SettingsSegmentTabs
          dataGroup="control"
          ariaLabel={webT("settings.control.tabsAria")}
          activeId={activeTab}
          onSelect={onSelectTab}
          tabs={[
            { id: "computer", label: webT("settings.section.computerUse") },
            { id: "browser", label: webT("settings.section.browser") },
            { id: "devices", label: webT("settings.section.phoneDevices") },
          ]}
        />
      </div>

      <div
        key={activeTab}
        data-control-hub-panel={activeTab}
        data-settings-tab-panel={activeTab}
        style={{
          display: "flex",
          flex: "1 1 0%",
          flexDirection: "column",
          minHeight: 0,
          minWidth: 0,
          overflow: "auto",
        }}
      >
        {children}
      </div>
    </div>
  );
}
