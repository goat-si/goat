import { HostErrorText } from "../../../../i18n/HostErrorText";
// Settings › Devices screen (lane goat2_device_settings_page). Ported from GOAT 1's Settings › Integrations › Devices
// section, apps/web/src/components/settings/IntegrationsSettings.tsx:674-948 @ 916b5ccc1b2 (DeviceIntegrationSettings +
// DeviceIntegrationControls): the device hub switch (sends onboardingCompleted when turned on, turns agent access off
// when turned off), the simulator support row with Refresh, and Agent device access, which waits for device support.
// GOAT 2 differences: one machine (the host the app is connected to; device config is that host's
// <dataDir>/device/config.json), so there is no fan-out over environments; v1's tool version rows, SSH and EAS device
// hosts are not in GOAT 2's Stage 1 device support. Per-project overrides were a project-scope settings value in v1;
// GOAT 2 keeps them in the host's device config (projectAgentAccess), so they are listed here with Revoke.
import { AuthSettingsWriteScope } from "@goat/contracts";
import { useMessages } from "gt-react";
import { useState } from "react";
import type * as Api from "../surfaces.types.ts";
import { useWebT } from "../../../../i18n/index.ts";
import {
  AgentDeviceSetupStatus,
  agentDeviceDescription,
  DeviceHostDiagnostics,
  DeviceHubSetupStatus,
  deviceHubDescription,
  deviceHubReadiness,
  PlatformStatus,
  platformSetupStatus,
} from "../../../components/device/DeviceSetup";
import { DeviceHostUpdates } from "../../../components/device/DeviceHostUpdates";
import { SettingsPageContainer, SettingsRow, SettingsSection } from "../../../components/settings/settingsLayout";
import { Button } from "../../../components/ui/button";
import { Switch } from "../../../components/ui/switch";
import { AppAtomRegistryProvider } from "../../../rpc/atomRegistry";
import { deviceEnvironment, readProjectAgentAccess, useDeviceState, type DeviceConfigureRequest } from "../../state/device";
import { formatEnvironmentQueryError } from "../../../state/query";
import { useEnvironmentScope } from "../../state/session";
import { useAtomCommand } from "../../../state/use-atom-command";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { FallbackToastProviders } from "../V1AppRootOverlay";

type Props = import("react").ComponentProps<typeof Api.DeviceSettingsScreen>;
type Pending = "hub" | "check" | "agent" | `project:${string}`;

export function DeviceSettingsScreen(props: Props) {
  const t = useWebT();
  return (
    <AppAtomRegistryProvider>
      <FallbackToastProviders>
        <SettingsPageContainer>
          {props.target.kind === "local" ? (
            <DeviceSettingsControls projectTitles={props.projectTitles} />
          ) : props.target.kind === "loading" ? null : (
            <SettingsSection id="devices" title={t("settings.deviceSettings.sectionTitle")}>
              <p role="status" data-device-settings-remote="" className="px-3 py-3 text-xs text-muted-foreground sm:px-4">
                {props.target.kind === "remote"
                  ? t("settings.deviceSettings.remoteNotice", { machine: props.target.label })
                  : props.target.message}
              </p>
            </SettingsSection>
          )}
        </SettingsPageContainer>
      </FallbackToastProviders>
    </AppAtomRegistryProvider>
  );
}

function DeviceSettingsControls({ projectTitles }: { readonly projectTitles: Props["projectTitles"] }) {
  const t = useWebT();
  const m = useMessages();
  const environmentId = GOAT2_ENVIRONMENT_ID;
  const canConfigure = useEnvironmentScope(environmentId, AuthSettingsWriteScope);
  const { state, loaded, error: loadError } = useDeviceState(environmentId);
  const configure = useAtomCommand(deviceEnvironment.configure, { reportFailure: false });
  const list = useAtomCommand(deviceEnvironment.list, { reportFailure: false });
  const [pending, setPending] = useState<Pending | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const enabled = loaded && state.hostStatus !== "disabled";
  const { busy } = deviceHubReadiness(state);
  const failedDetail = state.hostStatus === "failed" ? (state.hostStatusDetail ?? null) : null;
  const overrides = Object.entries(readProjectAgentAccess(state)).sort(([a], [b]) =>
    (projectTitles[a] ?? a).localeCompare(projectTitles[b] ?? b),
  );

  const update = async (kind: Pending, input: DeviceConfigureRequest) => {
    if (!canConfigure) return;
    setPending(kind);
    setSaveError(null);
    const result = await configure({ environmentId, input });
    setPending(null);
    if (result._tag === "Failure") setSaveError(formatEnvironmentQueryError(result.cause));
  };

  return (
    <>
      <SettingsSection id="devices" title={t("settings.deviceSettings.sectionTitle")}>
        {!canConfigure ? (
          <p role="status" className="px-3 pt-3 text-xs text-muted-foreground sm:px-4">
            {t("settings.deviceSettings.readOnly")}
          </p>
        ) : null}
        <SettingsRow
          id="device-support"
          title={t("settings.deviceSettings.supportTitle")}
          description={m(deviceHubDescription)}
          status={
            loadError !== null && !loaded ? (
              <p role="alert" className="text-destructive"><HostErrorText message={loadError} /></p>
            ) : failedDetail !== null ? (
              <p role="alert" className="whitespace-pre-line break-words text-destructive">{failedDetail}</p>
            ) : enabled ? (
              <DeviceHubSetupStatus state={state} pending={pending === "hub"} compact />
            ) : null
          }
          control={
            <Switch
              checked={enabled}
              disabled={!canConfigure || !loaded || busy || pending !== null}
              aria-label={t("settings.deviceSettings.supportTitle")}
              onCheckedChange={(checked) =>
                void update(
                  "hub",
                  checked
                    ? { enableDeviceSupport: true, onboardingCompleted: true }
                    : { enableDeviceSupport: false, enableAgentDeviceAccess: false },
                )
              }
            />
          }
        />
        {enabled ? (
          <SettingsRow
            id="device-platform-support"
            title={t("settings.deviceSettings.platformTitle")}
            status={
              <div className="space-y-2">
                <PlatformStatus compact platform="iOS" status={platformSetupStatus(state, "ios")} />
                <DeviceHostDiagnostics
                  hosts={state.hosts.filter((host) => host.kind === "local")}
                  hostStatuses={state.hostStatuses}
                />
              </div>
            }
            control={
              <Button
                size="sm"
                variant="outline"
                disabled={busy || pending !== null}
                onClick={() => {
                  setPending("check");
                  void list({ environmentId, input: {} }).finally(() => setPending(null));
                }}
              >
                {pending === "check" ? t("settings.deviceSettings.checking") : t("settings.deviceSettings.refresh")}
              </Button>
            }
          />
        ) : null}
        <SettingsRow
          id="agent-device-access"
          title={t("settings.deviceSettings.agentTitle")}
          description={
            <>
              {m(agentDeviceDescription)} {t("settings.deviceSettings.personOnly")}
            </>
          }
          status={
            !loaded ? null : !enabled ? (
              t("settings.deviceSettings.needsSupport")
            ) : (
              <AgentDeviceSetupStatus state={state} pending={pending === "agent"} compact />
            )
          }
          control={
            <Switch
              checked={enabled && state.agentAccessEnabled}
              disabled={!canConfigure || !enabled || busy || pending !== null}
              aria-label={t("settings.deviceSettings.agentTitle")}
              onCheckedChange={(checked) => void update("agent", { enableAgentDeviceAccess: Boolean(checked) })}
            />
          }
        />
        {enabled ? <DeviceHostUpdates state={state} environmentId={environmentId} /> : null}
        {saveError !== null ? (
          <p role="alert" className="px-3 pb-3 text-xs text-destructive sm:px-4">
            {t("settings.deviceSettings.saveFailed", { error: saveError })}
          </p>
        ) : null}
      </SettingsSection>
      <SettingsSection id="device-project-overrides" title={t("settings.deviceSettings.overridesTitle")}>
        <p className="px-3 pt-3 text-xs text-muted-foreground sm:px-4">{t("settings.deviceSettings.overridesDescription")}</p>
        {!loaded ? null : overrides.length === 0 ? (
          <p className="px-3 py-3 text-xs text-muted-foreground sm:px-4">{t("settings.deviceSettings.overridesEmpty")}</p>
        ) : (
          overrides.map(([projectId, allowed]) => (
            <SettingsRow
              key={projectId}
              data-device-project-override={projectId}
              title={projectTitles[projectId] ?? t("settings.deviceSettings.unknownProject", { id: projectId })}
              description={allowed ? t("settings.deviceSettings.overrideAllowed") : t("settings.deviceSettings.overrideBlocked")}
              control={
                <Button
                  size="sm"
                  variant="outline"
                  disabled={!canConfigure || pending !== null}
                  onClick={() =>
                    void update(`project:${projectId}`, {
                      // Revoking leaves the project not allowed: back to the machine setting when that is off,
                      // blocked when the machine allows every project. A blocked project just returns to the default.
                      projectAgentAccess: { [projectId]: allowed && state.agentAccessEnabled ? false : null },
                    })
                  }
                >
                  {allowed ? t("settings.deviceSettings.revoke") : t("settings.deviceSettings.useMachineSetting")}
                </Button>
              }
            />
          ))
        )}
      </SettingsSection>
    </>
  );
}
