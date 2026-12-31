import { useLatestRef } from "../lib/useLatest.ts";
import { useWebT } from "../i18n/index.ts";
import { INK, MUTED, text } from "../providers/ui.tsx";
import { V1Boundary } from "../surfaces.ts";
import { AgentBrowserCard } from "./AgentBrowserCard.tsx";
import { BrowserPairingCard } from "./browser/BrowserPairingCard.tsx";
import { ChromeExtensionBridgeCard } from "./ChromeExtensionBridgeCard.tsx";
import { GeneralBrowserSection } from "./general/GeneralBrowserSection.tsx";
import { FactRow, StatusPill } from "./projects/styles.tsx";
import { useScopedHostSettingsFeed } from "./scopedHostSettings.ts";
import { SETTINGS_BROWSER_PATH } from "./SettingsMode.tsx";
import { SettingsPageShell } from "./SettingsPageShell.tsx";
import { SettingsScopeSentence } from "./settingsScope.tsx";
import { useSettingsV1Location } from "./useSettingsV1Location.ts";

export { SETTINGS_BROWSER_PATH };

export function BrowserSettingsMain() {
  const webT = useWebT();
  useSettingsV1Location(SETTINGS_BROWSER_PATH);

  const {
    liveSettings,
    setLiveSettings,
    status: settingsStatus,
    unavailableReason,
    isAllEnvironments,
    remoteMachine,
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
        <FactRow>
          <StatusPill
            dot
            tone={settingsStatus !== "live" ? "muted" : accessEnabled ? "ready" : "muted"}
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
          {settingsStatus === "live" ? (
            <StatusPill
              label={
                blockedCount === 0
                  ? webT("settings.browser.blockedCountZero")
                  : webT("settings.browser.blockedCount", { count: blockedCount })
              }
            />
          ) : null}
        </FactRow>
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

      <ChromeExtensionBridgeCard
        key={`chrome-bridge-${scopeGeneration}`}
        remoteMachineId={remoteMachine?.nodeId ?? null}
        isAllEnvironments={isAllEnvironments}
        hostAvailable={settingsStatus !== "unavailable"}
        scopeGeneration={scopeGeneration}
      />

      <BrowserPairingCard
        key={`browser-pairing-${scopeGeneration}`}
        remoteMachineId={remoteMachine?.nodeId ?? null}
        isAllEnvironments={isAllEnvironments}
        hostAvailable={settingsStatus === "live"}
        scopeGeneration={scopeGeneration}
      />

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
