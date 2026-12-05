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
import { useState } from "react";
import type * as Api from "../surfaces.types.ts";
import { useWebT } from "../../../../i18n/index.ts";
import {
  DeviceHostDiagnostics,
  deviceHubReadiness,
  platformSetupStatus,
} from "../../../components/device/DeviceSetup";
import { CheckIcon, CircleAlertIcon, ChevronDownIcon, PlusIcon, RefreshCwIcon, SmartphoneIcon } from "../../../components/solar";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "../../../components/ui/collapsible";
import { DeviceAuthModal } from "./DeviceAuthModal";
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
        <SettingsPageContainer className="[html:lang(ko)_&]:break-keep">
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
  const environmentId = GOAT2_ENVIRONMENT_ID;
  const canConfigure = useEnvironmentScope(environmentId, AuthSettingsWriteScope);
  const { state, loaded, error: loadError } = useDeviceState(environmentId);
  const configure = useAtomCommand(deviceEnvironment.configure, { reportFailure: false });
  const list = useAtomCommand(deviceEnvironment.list, { reportFailure: false });
  const [modalOpen, setModalOpen] = useState(false);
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

  const status = loadError || state.hostStatus === "failed" ? t("settings.deviceSettings.attention") : !loaded || busy || pending === "check" ? t("settings.deviceSettings.checking") : !enabled ? t("settings.deviceSettings.off") : t("settings.deviceSettings.ready");
  const iosCount = state.devices.filter((d) => d.platform === "ios" && !d.physical).length;
  const androidCount = state.devices.filter((d) => d.platform === "android").length;
  const physicalCount = state.devices.filter((d) => d.platform === "ios" && d.physical).length;
  const badge = (text: string, ready: boolean, failed = false) => <span className="inline-flex items-center gap-1 text-xs text-muted-foreground">{ready ? <CheckIcon className="size-3.5 shrink-0" /> : failed ? <CircleAlertIcon className="size-3.5 shrink-0" /> : <span aria-hidden="true" className="size-2 shrink-0 rounded-full bg-muted-foreground/50" />}{text}</span>;
  const platformRow = (name: string, ready: boolean, count: number) => <div className="flex items-center justify-between gap-3"><span className="flex items-center gap-2"><SmartphoneIcon className="size-3.5 shrink-0" />{name}</span>{badge(count ? t("settings.deviceSettings.connected", { count }) : ready ? t("settings.deviceSettings.ready") : t("settings.deviceSettings.notDetected"), ready)}</div>;
  return <>
    <SettingsSection id="devices" title={t("settings.deviceSettings.sectionTitle")}>
      {!canConfigure && <p role="status" className="px-3 pt-3 text-xs text-muted-foreground sm:px-4">{t("settings.deviceSettings.readOnly")}</p>}
      <SettingsRow id="device-support" title={t("settings.deviceSettings.supportTitle")} description={t("settings.deviceSettings.supportDescription")}
        status={<div className="space-y-1">{badge(status, enabled && state.hostStatus === "ready", !!loadError || state.hostStatus === "failed")}{loadError && <p role="alert" className="text-destructive"><HostErrorText message={loadError} /></p>}{failedDetail && <p role="alert" className="text-destructive">{failedDetail}</p>}</div>}
        control={<Switch className="relative before:absolute before:inset-1/2 before:size-6 before:-translate-x-1/2 before:-translate-y-1/2" checked={enabled} disabled={!canConfigure || !loaded || busy || pending !== null} aria-label={t("settings.deviceSettings.supportTitle")} onCheckedChange={(checked) => void update("hub", checked ? { enableDeviceSupport: true, onboardingCompleted: true } : { enableDeviceSupport: false, enableAgentDeviceAccess: false })} />} />
      {enabled && <SettingsRow id="device-platform-support" title={t("settings.deviceSettings.platformTitle")} status={<div className="space-y-2">{platformRow(t("settings.deviceSettings.iosSimulators"), platformSetupStatus(state, "ios").ready, iosCount)}{platformRow(t("settings.deviceSettings.androidDevices"), platformSetupStatus(state, "android").ready, androidCount)}<div className="flex items-center justify-between gap-3"><span className="flex items-center gap-2"><SmartphoneIcon className="size-3.5 shrink-0" />{t("settings.deviceSettings.physicalApple")}</span>{badge(physicalCount ? t("settings.deviceSettings.connected", { count: physicalCount }) : t("settings.deviceSettings.physicalReady"), true)}</div></div>}
        control={<div className="flex flex-wrap gap-2"><Button size="sm" variant="outline" disabled={busy || pending !== null} onClick={() => { setPending("check"); void list({ environmentId, input: {} }).finally(() => setPending(null)); }}><RefreshCwIcon className="size-3.5 shrink-0" />{pending === "check" ? t("settings.deviceSettings.checking") : t("settings.deviceSettings.refresh")}</Button><Button size="sm" className="bg-foreground text-background hover:bg-foreground/90 border-foreground" disabled={!canConfigure || !enabled || busy || pending !== null} onClick={() => setModalOpen(true)}><PlusIcon className="size-3.5 shrink-0" />{t("settings.deviceSettings.connectPhysical")}</Button></div>} />}
      {!enabled && <div id="device-platform-support" tabIndex={-1} className="sr-only" />}
      {saveError && <p role="alert" className="px-3 pb-3 text-xs text-destructive sm:px-4">{t("settings.deviceSettings.saveFailed", { error: saveError })}</p>}
    </SettingsSection>
    <SettingsSection title={t("settings.deviceSettings.agentCardTitle")}>
      <SettingsRow id="agent-device-access" title={t("settings.deviceSettings.agentToggleTitle")} description={t("settings.deviceSettings.agentDescription")} status={badge(!enabled ? t("settings.deviceSettings.needsSupport") : state.agentAccessEnabled ? t("settings.deviceSettings.ready") : t("settings.deviceSettings.off"), enabled && state.agentAccessEnabled)} control={<Switch className="relative before:absolute before:inset-1/2 before:size-6 before:-translate-x-1/2 before:-translate-y-1/2" checked={enabled && state.agentAccessEnabled} disabled={!canConfigure || !enabled || busy || pending !== null} aria-label={t("settings.deviceSettings.agentToggleTitle")} onCheckedChange={(checked) => void update("agent", { enableAgentDeviceAccess: Boolean(checked) })} />} />
      <SettingsRow title={t("settings.deviceSettings.autoReclaim")} description={t("settings.deviceSettings.autoReclaimNote")} status={badge(t("settings.deviceSettings.ready"), true)} />
      {overrides.length ? <div id="device-project-overrides" tabIndex={-1}><p className="px-3 pt-3 text-xs font-medium sm:px-4">{t("settings.deviceSettings.overridesTitle")}</p>{overrides.map(([projectId, allowed]) => <SettingsRow key={projectId} data-device-project-override={projectId} title={projectTitles[projectId] ?? t("settings.deviceSettings.unknownProject", { id: projectId })} description={allowed ? t("settings.deviceSettings.overrideAllowed") : t("settings.deviceSettings.overrideBlocked")} control={<Button size="sm" variant="outline" disabled={!canConfigure || pending !== null} onClick={() => void update(`project:${projectId}`, { projectAgentAccess: { [projectId]: allowed && state.agentAccessEnabled ? false : null } })}>{allowed ? t("settings.deviceSettings.revoke") : t("settings.deviceSettings.useMachineSetting")}</Button>} />)}</div> : <div id="device-project-overrides" tabIndex={-1} className="sr-only" />}
    </SettingsSection>
    <SettingsSection hideTitle title={t("settings.deviceSettings.diagnosticsTitle")}><Collapsible defaultOpen={false}><CollapsibleTrigger className="group flex w-full items-center justify-between gap-3 px-4 py-3 text-left"><span><span className="block text-sm font-medium">{t("settings.deviceSettings.diagnosticsTitle")}</span><span className="text-xs text-muted-foreground">{t("settings.deviceSettings.diagnosticsSummary")}</span></span><ChevronDownIcon className="size-4 shrink-0 transition-transform group-data-[panel-open]:rotate-180" /></CollapsibleTrigger><CollapsiblePanel className="space-y-3 px-4 pb-4 text-xs"><h3 className="font-medium">{t("settings.deviceSettings.toolVersions")}</h3>{state.hosts.map((host) => <pre key={host.id} className="overflow-x-auto whitespace-pre-wrap break-words rounded-md bg-muted p-3 font-mono"><code>{host.label}: {JSON.stringify(host.tools ?? {}, null, 2)}</code></pre>)}<h3 className="font-medium">{t("settings.deviceSettings.hostDiagnostics")}</h3>{Object.keys(state.hostStatuses).length === 0 && <p>{t("settings.deviceSettings.noDiagnostics")}</p>}<DeviceHostDiagnostics hosts={state.hosts} hostStatuses={state.hostStatuses} /><DeviceHostUpdates state={state} environmentId={environmentId} /><h3 className="font-medium">{t("settings.deviceSettings.errors")}</h3><pre className="overflow-x-auto whitespace-pre-wrap break-words rounded-md bg-muted p-3 font-mono"><code>{JSON.stringify(state.hostStatuses, null, 2)}</code></pre></CollapsiblePanel></Collapsible></SettingsSection>
    <DeviceAuthModal open={modalOpen} onOpenChange={setModalOpen} environmentId={environmentId} state={state} canConfigure={canConfigure} />
  </>;
}
