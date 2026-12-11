// Settings › Browser (Controls group): unifies Agent Browser access & blocked sites,
// honest Chrome extension Native Messaging connection details, and built-in browser preferences.
import { useState } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import { useWebT } from "../i18n/index.ts";
import { INK, MUTED, text } from "../providers/ui.tsx";
import { V1Boundary } from "../surfaces.ts";
import { AgentBrowserCard } from "./AgentBrowserCard.tsx";
import { GeneralBrowserSection } from "./general/GeneralBrowserSection.tsx";
import { CARD_STYLE, SECONDARY_BUTTON, StatusPill } from "./projects/styles.tsx";
import { useScopedHostSettingsFeed } from "./scopedHostSettings.ts";
import { SETTINGS_BROWSER_PATH } from "./SettingsMode.tsx";
import { SettingsPageShell } from "./SettingsPageShell.tsx";
import { SettingsScopeSentence } from "./settingsScope.tsx";
import { useSettingsV1Location } from "./useSettingsV1Location.ts";

export { SETTINGS_BROWSER_PATH };

export function BrowserSettingsMain() {
  const webT = useWebT();
  const [detailsOpen, setDetailsOpen] = useState(false);
  useSettingsV1Location(SETTINGS_BROWSER_PATH);

  const {
    liveSettings,
    setLiveSettings,
    status: settingsStatus,
    unavailableReason,
    isAllEnvironments,
    scopeGeneration,
    savePatch,
  } = useScopedHostSettingsFeed();
  const scopeGenRef = useLatestRef(scopeGeneration);

  const accessEnabled = liveSettings?.enableAgentBrowserAccess ?? true;
  const blockedCount = liveSettings?.blockedBrowserHosts?.length ?? 0;

  return (
    <SettingsPageShell dataPage="browser">
      <header
        id="browser-overview"
        tabIndex={-1}
        style={{ display: "flex", flexDirection: "column", gap: 10 }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{webT("settings.browser.title")}</h1>
          <p style={{ ...text(13, MUTED), margin: 0, maxWidth: "64ch" }}>
            {webT("settings.browser.subtitle")}
          </p>
        </div>
        <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
          <StatusPill
            dot
            tone={settingsStatus === "unavailable" ? "muted" : accessEnabled ? "ready" : "muted"}
            label={
              settingsStatus === "unavailable"
                ? webT("settings.computerUse.status.hostOffline")
                : settingsStatus === "loading"
                  ? webT("settings.computerUse.status.loading")
                  : accessEnabled
                    ? webT("settings.browser.statusOn")
                    : webT("settings.browser.statusOff")
            }
          />
          <StatusPill
            label={
              blockedCount === 0
                ? webT("settings.browser.blockedCountZero")
                : webT("settings.browser.blockedCount", { count: blockedCount })
            }
          />
        </div>
      </header>

      <SettingsScopeSentence compact />

      <div id="agent-browser-access" tabIndex={-1}>
        <AgentBrowserCard
          key={`agent-browser-${scopeGeneration}`}
          hostSettings={liveSettings}
          settingsStatus={settingsStatus}
          unavailableReason={unavailableReason}
          isAllEnvironments={isAllEnvironments}
          scopeGeneration={scopeGeneration}
          currentScopeGeneration={() => scopeGenRef.current}
          savePatch={savePatch}
          onSaved={(apply) => setLiveSettings((current) => (current ? apply(current) : current))}
        />
      </div>

      {/* Honest local Chrome Extension Native Messaging section (no fake switches or Planned shells). */}
      <section
        id="chrome-extension-bridge"
        tabIndex={-1}
        aria-label={webT("settings.browser.extensionTitle")}
        data-chrome-extension-card=""
        style={CARD_STYLE}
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
          <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0, flex: "1 1 260px" }}>
            <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 8 }}>
              <h2 style={{ ...text(14, INK, 600), margin: 0 }}>{webT("settings.browser.extensionTitle")}</h2>
              <StatusPill dot tone="muted" label={webT("settings.browser.extensionStatusBuiltin")} />
            </div>
            <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "62ch" }}>
              {webT("settings.browser.extensionDescription")}
            </p>
          </div>
          <button
            type="button"
            data-settings-disclosure=""
            aria-expanded={detailsOpen}
            onClick={() => setDetailsOpen((open) => !open)}
            style={SECONDARY_BUTTON}
          >
            {detailsOpen
              ? webT("settings.browser.extensionHowItWorksHide")
              : webT("settings.browser.extensionHowItWorks")}
          </button>
        </div>

        <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "64ch" }}>
          {webT("settings.browser.extensionStatusDetail")}
        </p>

        {detailsOpen ? (
          <ul
            data-chrome-extension-details=""
            style={{
              margin: 0,
              paddingLeft: 18,
              display: "flex",
              flexDirection: "column",
              gap: 6,
              borderTop: "1px solid var(--border-subtle, var(--goat2-line, #F0F0F0))",
              paddingTop: 12,
              ...text(12, MUTED),
            }}
          >
            <li>{webT("settings.browser.extensionPoint1")}</li>
            <li>{webT("settings.browser.extensionPoint2")}</li>
            <li>{webT("settings.browser.extensionPoint3")}</li>
          </ul>
        ) : null}
      </section>

      {/* Built-in browser preferences (shared with GeneralBrowserSection). */}
      <V1Boundary
        style={{
          backgroundColor: "transparent",
          display: "flex",
          flexDirection: "column",
          minWidth: 0,
        }}
      >
        <GeneralBrowserSection />
      </V1Boundary>
    </SettingsPageShell>
  );
}
