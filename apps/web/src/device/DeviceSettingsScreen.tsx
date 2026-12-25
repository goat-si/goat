// The lazy English strings this screen names (src/i18n/groups, P14-4b): registered before any of its modules render.
import "../i18n/groups/devices.ts";
import { visibleInterval } from "../lib/visibleInterval.ts";
import { HostErrorText } from "../i18n/HostErrorText";
// Settings › Devices screen (lane goat2_device_settings_page). Ported from GOAT 1's Settings › Integrations › Devices
// section, apps/web/src/components/settings/IntegrationsSettings.tsx:674-948 @ 916b5ccc1b2 (DeviceIntegrationSettings +
// DeviceIntegrationControls): the device hub switch (sends onboardingCompleted when turned on, turns agent access off
// when turned off), the simulator support row with Refresh, and Agent device access, which waits for device support.
// GOAT 2 differences: one machine (the host the app is connected to; device config is that host's
// <dataDir>/device/config.json), so there is no fan-out over environments; v1's tool version rows, SSH and EAS device
// hosts are not in GOAT 2's Stage 1 device support. Per-project overrides were a project-scope settings value in v1;
// GOAT 2 keeps them in the host's device config (projectAgentAccess), so they are listed here with Revoke.
import { AuthSettingsWriteScope, type DeviceServiceState } from "@goat2/contracts";
import { useEffect, useRef, useState } from "react";
import type * as Api from "../surfaces.types.ts";
import { useWebT } from "../i18n/index.ts";
import {
  DeviceHostDiagnostics,
  deviceHubReadiness,
  platformSetupStatus,
} from "../components/device/DeviceSetup";
import { CheckIcon, CircleAlertIcon, ChevronDownIcon, LockIcon, PlusIcon, RefreshCwIcon, SmartphoneIcon } from "../components/solar";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "../components/ui/collapsible";
import { DeviceAuthModal } from "./DeviceAuthModal";
import { DeviceHostUpdates } from "../components/device/DeviceHostUpdates";
import { SettingsPageContainer, SettingsRow, SettingsSection } from "../components/settings/settingsLayout";
import { Button } from "../components/ui/button";
import { Switch } from "../components/ui/switch";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import {
  deviceEnvironment,
  readBlockSensitiveApps,
  readPhoneSecureScreenCurtain,
  readDevicePhysicalMeta,
  readProjectAgentAccess,
  useDeviceState,
  type DeviceConfigureRequest,
  type PhysicalIosDeviceInfo,
} from "../state/device";
import { deviceErrorText, formatDeviceError } from "./deviceErrorText.ts";
import {
  type PhysicalIosRecovery,
  physicalIosRecoveryFromDetails,
  physicalIosRecoveryOf,
} from "../state/deviceRequestError";
import { useEnvironmentScope } from "../state/session";
import { useAtomCommand } from "../state/use-atom-command";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import type { MachineRef } from "@goat2/contracts-rs";
import type { DeviceServiceState as RemoteDeviceState } from "@goat2/contracts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import { useHostCapability } from "../host/hostCapabilityHook.ts";
import { EMPTY_DEVICE_STATE, parsePhysicalIosList } from "../state/device";
import { FallbackToastProviders } from "../V1AppRootOverlay";

type Props = import("react").ComponentProps<typeof Api.DeviceSettingsScreen>;
type Pending = "hub" | "check" | "agent" | "sensitive" | "curtain" | `project:${string}`;
type PhysicalLoadState = "idle" | "loading" | "ready" | "error";

interface PhysicalDeviceRow {
  readonly id: string;
  readonly platform: "ios" | "android";
  readonly name: string;
  readonly model: string | null;
  readonly osVersion: string | null;
  readonly transport: "usb" | "wifi" | null;
  readonly pairedWifi: boolean;
  readonly locked: boolean;
  readonly paused: boolean;
  readonly waitAuthReason: string | null;
  readonly allowControl: boolean | null;
}

function formatVisibleHostTools(tools: DeviceServiceState["hosts"][number]["tools"]): unknown {
  if (!tools) return {};
  const hasAgent =
    Boolean(tools.agent.requiredVersion) ||
    tools.agent.installedVersions.length > 0 ||
    tools.agent.runningVersion !== null;
  return hasAgent ? tools : { hub: tools.hub };
}

function formatIosVersion(iosVersion: string | null, deviceClass: string | null): string | null {
  const trimmed = iosVersion?.trim();
  if (!trimmed) return null;
  if (/^(?:iOS|iPadOS)\b/iu.test(trimmed)) return trimmed;
  return `${deviceClass?.toLowerCase() === "ipad" ? "iPadOS" : "iOS"} ${trimmed}`;
}

function collectPhysicalDevices(
  state: DeviceServiceState,
  physicalIos: readonly PhysicalIosDeviceInfo[],
): readonly PhysicalDeviceRow[] {
  const byId = new Map<string, PhysicalDeviceRow>();
  for (const item of physicalIos) {
    const model =
      item.productType?.trim() ||
      (item.deviceClass && !item.name.toLowerCase().includes(item.deviceClass.toLowerCase())
        ? item.deviceClass
        : null);
    byId.set(item.udid, {
      id: item.udid,
      platform: "ios",
      name: item.name,
      model,
      osVersion: formatIosVersion(item.iosVersion, item.deviceClass),
      transport: item.transport,
      pairedWifi: item.pairedWifi === true,
      locked: item.locked === true,
      paused: item.paused === true,
      waitAuthReason: null,
      allowControl: item.allowControl,
    });
  }
  for (const device of state.devices) {
    if (!device.physical || (device.platform !== "ios" && device.platform !== "android")) continue;
    const meta = readDevicePhysicalMeta(device);
    const existing = byId.get(device.id);
    if (existing) {
      byId.set(device.id, {
        ...existing,
        osVersion: existing.osVersion ?? (device.version?.trim() || null),
        transport: existing.transport ?? meta.transport,
        paused: existing.paused || meta.paused === true,
        waitAuthReason: meta.waitAuth?.reason ?? existing.waitAuthReason,
        allowControl: existing.allowControl ?? meta.allowControl,
      });
      continue;
    }
    const transport =
      meta.transport ?? (device.platform === "android" ? (meta.wirelessAdb ? "wifi" : "usb") : null);
    byId.set(device.id, {
      id: device.id,
      platform: device.platform,
      name: device.name,
      model: null,
      osVersion: device.version?.trim() || null,
      transport,
      pairedWifi: device.platform === "android" && meta.wirelessAdb,
      locked: false,
      paused: meta.paused === true,
      waitAuthReason: meta.waitAuth?.reason ?? null,
      allowControl: meta.allowControl,
    });
  }
  return [...byId.values()];
}

export function DeviceSettingsScreen(props: Props) {
  const t = useWebT();
  return (
    <AppAtomRegistryProvider>
      <FallbackToastProviders>
        <SettingsPageContainer className="[html:lang(ko)_&]:break-keep">
          {props.target.kind === "local" ? (
            <>
              <LocalDeviceSettingsControls projectTitles={props.projectTitles} />
              {props.afterDevicesSlot}
            </>
          ) : props.target.kind === "loading" ? null : props.target.kind === "remote" && props.target.machine ? (
            <RemoteOrNotice machine={props.target.machine} label={props.target.label} projectTitles={props.projectTitles} />
          ) : (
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

/** A failed physical discovery may name the person's next step on that machine (issue 5564). */
type SourceResult<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly error: string; readonly recovery?: PhysicalIosRecovery | null };

/** Where Settings > Devices reads and changes a machine's device setup: this machine's device API, or another
 * machine's device service over Pen 2 (device_settings). */
interface DeviceSettingsSource {
  /** Another machine: connecting a device and tool updates need that machine itself. */
  readonly remote: boolean;
  /** The other machine's name, for steps a person takes there. */
  readonly machineLabel?: string;
  readonly canConfigure: boolean;
  readonly state: DeviceServiceState;
  readonly loaded: boolean;
  readonly loadError: string | null;
  readonly configure: (input: DeviceConfigureRequest) => Promise<SourceResult<unknown>>;
  readonly list: () => Promise<SourceResult<unknown>>;
  readonly physicalList: () => Promise<SourceResult<readonly PhysicalIosDeviceInfo[]>>;
  readonly physicalControlMode: (input: { udid: string; allowControl: boolean }) => Promise<SourceResult<unknown>>;
  /** Grants or revokes agent control of a physical Android phone; absent where the machine offers no way to change it. */
  readonly androidControlMode?: (input: { serial: string; allowControl: boolean }) => Promise<SourceResult<unknown>>;
}

function LocalDeviceSettingsControls({ projectTitles }: { readonly projectTitles: Props["projectTitles"] }) {
  const environmentId = GOAT2_ENVIRONMENT_ID;
  const canConfigure = useEnvironmentScope(environmentId, AuthSettingsWriteScope);
  const t = useWebT();
  const { state, loaded, error } = useDeviceState(environmentId);
  const configure = useAtomCommand(deviceEnvironment.configure, { reportFailure: false });
  const list = useAtomCommand(deviceEnvironment.list, { reportFailure: false });
  const physicalList = useAtomCommand(deviceEnvironment.physicalList, { reportFailure: false });
  const physicalControlMode = useAtomCommand(deviceEnvironment.physicalControlMode, { reportFailure: false });
  const androidControlMode = useAtomCommand(deviceEnvironment.androidControlMode, { reportFailure: false });
  type Exit<T> = { readonly _tag: "Success"; readonly value: T } | { readonly _tag: "Failure"; readonly cause: unknown };
  const wrap = <T,>(result: Exit<T>): SourceResult<T> =>
    result._tag === "Success" ? { ok: true, value: result.value } : { ok: false, error: formatDeviceError(result.cause as never) };
  const source: DeviceSettingsSource = {
    remote: false,
    canConfigure,
    state,
    loaded,
    loadError: error === null ? null : deviceErrorText(error, t),
    configure: async (input) => wrap(await configure({ environmentId, input }) as Exit<unknown>),
    list: async () => wrap(await list({ environmentId, input: {} }) as Exit<unknown>),
    physicalList: async () => {
      const result = await physicalList({ environmentId, input: {} }) as Exit<readonly PhysicalIosDeviceInfo[]>;
      return result._tag === "Success"
        ? { ok: true, value: result.value }
        : { ok: false, error: formatDeviceError(result.cause as never), recovery: physicalIosRecoveryOf(result.cause as never) };
    },
    physicalControlMode: async (input) => wrap(await physicalControlMode({ environmentId, input }) as Exit<unknown>),
    androidControlMode: async (input) => wrap(await androidControlMode({ environmentId, input }) as Exit<unknown>),
  };
  return <DeviceSettingsControls projectTitles={projectTitles} source={source} />;
}

/** How often another machine's device state is read again while the page is open (it has no event stream here). */
const REMOTE_DEVICE_POLL_MS = 5000;

function RemoteOrNotice({ machine, label, projectTitles }: { readonly machine: MachineRef; readonly label: string; readonly projectTitles: Props["projectTitles"] }) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const remoteDevices = useHostCapability(client, "remoteDevices") === true;
  if (!client || !remoteDevices) {
    return (
      <SettingsSection id="devices" title={t("settings.deviceSettings.sectionTitle")}>
        <p role="status" data-device-settings-remote="" className="px-3 py-3 text-xs text-muted-foreground sm:px-4">
          {t("settings.deviceSettings.remoteNotice", { machine: label })}
        </p>
      </SettingsSection>
    );
  }
  return <RemoteDeviceSettingsControls key={machine.nodeId} client={client} machine={machine} label={label} projectTitles={projectTitles} />;
}

function RemoteDeviceSettingsControls({ client, machine, label, projectTitles }: { readonly client: HostClient; readonly machine: MachineRef; readonly label: string; readonly projectTitles: Props["projectTitles"] }) {
  const t = useWebT();
  const [state, setState] = useState<DeviceServiceState>(EMPTY_DEVICE_STATE);
  const [loaded, setLoaded] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const mountedRef = useRef(true);
  const send = async (request: Record<string, unknown>): Promise<SourceResult<unknown>> => {
    const result = await client.command({ type: "device_settings", request, machine } as never);
    if (!result.ok) {
      return {
        ok: false,
        error: result.error?.message ?? t("settings.deviceSettings.attention"),
        recovery: physicalIosRecoveryFromDetails(result.error?.details),
      };
    }
    return { ok: true, value: (result.value as { deviceSettings?: unknown } | undefined)?.deviceSettings };
  };
  const takeState = (value: unknown) => {
    if (mountedRef.current && value && typeof value === "object" && "devices" in value) {
      setState(value as RemoteDeviceState as DeviceServiceState);
      setLoaded(true);
      setLoadError(null);
    }
  };
  const readState = async () => {
    const result = await send({ kind: "state" });
    if (!mountedRef.current) return;
    if (result.ok) takeState(result.value);
    else setLoadError(result.error);
  };
  // oxlint-disable-next-line goat/react-effect-budget -- read another machine's device state on mount and every few seconds (no event stream crosses Pen 2)
  useEffect(() => {
    mountedRef.current = true;
    void readState();
    const stopPolling = visibleInterval(() => void readState(), REMOTE_DEVICE_POLL_MS);
    return () => {
      mountedRef.current = false;
      stopPolling();
    };
  }, [client, machine.nodeId]);
  const source: DeviceSettingsSource = {
    remote: true,
    machineLabel: label,
    canConfigure: true,
    state,
    loaded,
    loadError,
    configure: async (input) => {
      const result = await send({ kind: "configure", ...input });
      if (result.ok) takeState(result.value);
      return result;
    },
    list: async () => {
      const result = await send({ kind: "list" });
      if (result.ok) takeState(result.value);
      return result;
    },
    physicalList: async () => {
      const result = await send({ kind: "physicalIosList" });
      if (!result.ok) return result;
      try {
        return { ok: true, value: parsePhysicalIosList(result.value) };
      } catch (error) {
        return { ok: false, error: deviceErrorText(error instanceof Error ? error.message : String(error)) };
      }
    },
    physicalControlMode: async (input) => send({ kind: "physicalIosControlMode", udid: input.udid, allowControl: input.allowControl }),
  };
  return (
    <>
      <p data-device-settings-remote-note="" className="px-1 text-xs text-muted-foreground">
        {t("settings.deviceSettings.remoteOn", { machine: label })}
      </p>
      <DeviceSettingsControls projectTitles={projectTitles} source={source} />
    </>
  );
}

// Outside the component: React Compiler does not compile try/finally.
async function toggleDeviceControl(
  { source, canConfigure, canToggleControl, controlPending, setControlPending, setSaveError, refreshPhysical }: {
    readonly source: DeviceSettingsSource;
    readonly canConfigure: boolean;
    readonly canToggleControl: (device: PhysicalDeviceRow) => boolean;
    readonly controlPending: string | null;
    readonly setControlPending: (id: string | null) => void;
    readonly setSaveError: (error: string | null) => void;
    readonly refreshPhysical: () => Promise<void>;
  },
  device: PhysicalDeviceRow,
) {
  const setAndroidControl = source.androidControlMode;
  if (!canConfigure || !canToggleControl(device) || controlPending !== null) return;
  if (device.platform === "android" && !setAndroidControl) return;
  setControlPending(device.id);
  setSaveError(null);
  try {
    if (device.platform === "android" && setAndroidControl) {
      // The host publishes the new state itself; the device state stream carries it to the row.
      const result = await setAndroidControl({ serial: device.id, allowControl: !device.allowControl });
      if (!result.ok) setSaveError(result.error);
    } else {
      const result = await source.physicalControlMode({ udid: device.id, allowControl: !device.allowControl });
      if (!result.ok) setSaveError(result.error);
      else await refreshPhysical();
    }
  } finally { setControlPending(null); }
}

function DeviceSettingsControls({ projectTitles, source }: { readonly projectTitles: Props["projectTitles"]; readonly source: DeviceSettingsSource }) {
  const t = useWebT();
  const environmentId = GOAT2_ENVIRONMENT_ID;
  const { canConfigure, state, loaded, loadError } = source;
  const [controlPending, setControlPending] = useState<string | null>(null);
  const [modal, setModal] = useState<{ open: boolean; tab: "apple" | "android"; seq: number; deviceId?: string }>({
    open: false,
    tab: "apple",
    seq: 0,
  });
  const [pending, setPending] = useState<Pending | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [physicalIos, setPhysicalIos] = useState<readonly PhysicalIosDeviceInfo[]>([]);
  const [physicalLoadState, setPhysicalLoadState] = useState<PhysicalLoadState>("idle");
  const [physicalRecovery, setPhysicalRecovery] = useState<PhysicalIosRecovery | null>(null);
  const physicalReqRef = useRef(0);
  const enabled = loaded && state.hostStatus !== "disabled";
  const canDiscoverPhysical = enabled && state.hostStatus !== "failed";
  const { busy } = deviceHubReadiness(state);
  const failedDetail = state.hostStatus === "failed" ? (state.hostStatusDetail ?? null) : null;
  const overrides = Object.entries(readProjectAgentAccess(state)).sort(([a], [b]) =>
    (projectTitles[a] ?? a).localeCompare(projectTitles[b] ?? b),
  );

  const refreshPhysical = async () => {
    const seq = ++physicalReqRef.current;
    setPhysicalLoadState((prev) => (prev === "ready" ? prev : "loading"));
    const result = await source.physicalList();
    if (physicalReqRef.current !== seq) return;
    if (result.ok) {
      setPhysicalIos(result.value);
      setPhysicalLoadState("ready");
      setPhysicalRecovery(null);
    } else {
      setPhysicalLoadState("error");
      setPhysicalRecovery(result.recovery ?? null);
    }
  };

  // oxlint-disable-next-line goat/react-effect-budget -- Trigger live physical iOS discovery when local device support is enabled and discard stale responses.
  useEffect(() => {
    if (!canDiscoverPhysical) {
      physicalReqRef.current += 1;
      setPhysicalIos([]);
      setPhysicalLoadState("idle");
      setPhysicalRecovery(null);
      return;
    }
    const seq = ++physicalReqRef.current;
    setPhysicalLoadState("loading");
    void source.physicalList().then((result) => {
      if (physicalReqRef.current !== seq) return;
      if (result.ok) {
        setPhysicalIos(result.value);
        setPhysicalLoadState("ready");
        setPhysicalRecovery(null);
      } else {
        setPhysicalLoadState("error");
        setPhysicalRecovery(result.recovery ?? null);
      }
    });
    return () => {
      physicalReqRef.current += 1;
    };
  }, [canDiscoverPhysical, environmentId]);

  const openModal = (tab: "apple" | "android", deviceId?: string) => {
    setModal((prev) => ({ open: true, tab, seq: prev.seq + 1, ...(deviceId !== undefined ? { deviceId } : {}) }));
  };

  const handleModalOpenChange = (open: boolean) => {
    setModal((prev) => ({ ...prev, open }));
    if (!open && canDiscoverPhysical) {
      void refreshPhysical();
    }
  };

  const canToggleControl = (device: PhysicalDeviceRow) =>
    device.allowControl !== null && (device.platform === "ios" || source.androidControlMode !== undefined);

  const toggleControl = (device: PhysicalDeviceRow) =>
    toggleDeviceControl({ source, canConfigure, canToggleControl, controlPending, setControlPending, setSaveError, refreshPhysical }, device);

  const refreshAll = () => {
    setPending("check");
    const tasks: Array<Promise<unknown>> = [source.list()];
    if (canDiscoverPhysical) tasks.push(refreshPhysical());
    void Promise.allSettled(tasks).finally(() => setPending(null));
  };

  const update = async (kind: Pending, input: DeviceConfigureRequest) => {
    if (!canConfigure) return;
    setPending(kind);
    setSaveError(null);
    const result = await source.configure(input);
    setPending(null);
    if (!result.ok) setSaveError(result.error);
  };

  const physicalDevices = enabled ? collectPhysicalDevices(state, physicalIos) : [];
  const blockSensitiveApps = readBlockSensitiveApps(state);
  const secureScreenCurtain = readPhoneSecureScreenCurtain(state);
  const status = loadError || state.hostStatus === "failed" ? t("settings.deviceSettings.attention") : !loaded || busy || pending === "check" ? t("settings.deviceSettings.checking") : !enabled ? t("settings.deviceSettings.off") : t("settings.deviceSettings.ready");
  const iosCount = state.devices.filter((d) => d.platform === "ios" && !d.physical).length;
  const androidCount = state.devices.filter((d) => d.platform === "android").length;
  const physicalCount = physicalDevices.filter((d) => d.platform === "ios").length;
  const badge = (text: string, ready: boolean, failed = false) => <span className="inline-flex items-center gap-1 text-xs text-muted-foreground">{ready ? <CheckIcon className="size-3.5 shrink-0" /> : failed ? <CircleAlertIcon className="size-3.5 shrink-0" /> : <span aria-hidden="true" className="size-2 shrink-0 rounded-full bg-muted-foreground/50" />}{text}</span>;
  const platformRow = (name: string, ready: boolean, count: number) => <div className="flex items-center justify-between gap-3"><span className="flex items-center gap-2"><SmartphoneIcon className="size-3.5 shrink-0" />{name}</span>{badge(count ? t("settings.deviceSettings.connected", { count }) : ready ? t("settings.deviceSettings.ready") : t("settings.deviceSettings.notDetected"), ready)}</div>;

  const deviceReadinessBadge = (device: PhysicalDeviceRow) => {
    if (device.locked) {
      return (
        <span data-physical-device-status="locked" className="inline-flex items-center gap-1 text-xs text-amber-700 dark:text-amber-300">
          <LockIcon className="size-3 shrink-0" />
          {t("settings.deviceSettings.deviceLocked")}
        </span>
      );
    }
    if (device.waitAuthReason) {
      return (
        <span data-physical-device-status="action-needed" className="inline-flex items-center gap-1 text-xs text-amber-700 dark:text-amber-300">
          <CircleAlertIcon className="size-3 shrink-0" />
          {t("settings.deviceSettings.deviceActionNeeded")}
        </span>
      );
    }
    if (device.paused) {
      return (
        <span data-physical-device-status="paused" className="inline-flex items-center gap-1 text-xs text-muted-foreground">
          <span aria-hidden="true" className="size-1.5 shrink-0 rounded-full bg-amber-500" />
          {t("settings.deviceSettings.devicePaused")}
        </span>
      );
    }
    if (device.allowControl === true) {
      return (
        <span data-physical-device-status="control-allowed" className="inline-flex items-center gap-1 text-xs text-muted-foreground">
          <CheckIcon className="size-3 shrink-0" />
          {t("settings.deviceSettings.deviceControlAllowed")}
        </span>
      );
    }
    if (device.allowControl === false) {
      return (
        <span data-physical-device-status="read-only" className="inline-flex items-center gap-1 text-xs text-muted-foreground">
          <span aria-hidden="true" className="size-1.5 shrink-0 rounded-full bg-muted-foreground/50" />
          {t("settings.deviceSettings.deviceReadOnly")}
        </span>
      );
    }
    return (
      <span data-physical-device-status="ready" className="inline-flex items-center gap-1 text-xs text-muted-foreground">
        <CheckIcon className="size-3 shrink-0" />
        {t("settings.deviceSettings.ready")}
      </span>
    );
  };

  return <>
    <SettingsSection id="devices" title={t("settings.deviceSettings.sectionTitle")}>
      {!canConfigure && <p role="status" className="px-3 pt-3 text-xs text-muted-foreground sm:px-4">{t("settings.deviceSettings.readOnly")}</p>}
      {/* With support off there is no platform row, so its search result lands on the switch that brings it back. */}
      <div id={loaded && !enabled ? "device-platform-support" : undefined} tabIndex={loaded && !enabled ? -1 : undefined}>
      <SettingsRow id="device-support" title={t("settings.deviceSettings.supportTitle")} description={t("settings.deviceSettings.supportDescription")}
        status={<div className="space-y-1">{badge(status, enabled && state.hostStatus === "ready", !!loadError || state.hostStatus === "failed")}{loadError && <p role="alert" className="text-destructive"><HostErrorText message={loadError} /></p>}{failedDetail && <p role="alert" className="text-destructive">{failedDetail}</p>}</div>}
        control={<Switch className="relative before:absolute before:inset-1/2 before:size-6 before:-translate-x-1/2 before:-translate-y-1/2" checked={enabled} disabled={!canConfigure || !loaded || busy || pending !== null} aria-label={t("settings.deviceSettings.supportTitle")} onCheckedChange={(checked) => void update("hub", checked ? { enableDeviceSupport: true, onboardingCompleted: true, enableAgentDeviceAccess: true } : { enableDeviceSupport: false })} />} />
      </div>
      {/* Directly under Device support so the reason agents get device_access_disabled is visible without scrolling. Support ON also turns agent access on (Phone Use ready, owner default); OFF leaves the choice alone (the host refuses agents while support is off). */}
      {/* No project differs from this row, so a search for the project settings lands on it. */}
      <div id={loaded && overrides.length === 0 ? "device-project-overrides" : undefined} tabIndex={loaded && overrides.length === 0 ? -1 : undefined}>
      <SettingsRow id="agent-device-access" title={t("settings.deviceSettings.agentToggleTitle")} description={t("settings.deviceSettings.agentDescription")} status={badge(!enabled ? t("settings.deviceSettings.needsSupport") : state.agentAccessEnabled ? t("settings.deviceSettings.ready") : t("settings.deviceSettings.off"), enabled && state.agentAccessEnabled)} control={<Switch className="relative before:absolute before:inset-1/2 before:size-6 before:-translate-x-1/2 before:-translate-y-1/2" checked={enabled && state.agentAccessEnabled} disabled={!canConfigure || !enabled || busy || pending !== null} aria-label={t("settings.deviceSettings.agentToggleTitle")} onCheckedChange={(checked) => void update("agent", { enableAgentDeviceAccess: Boolean(checked) })} />} />
      </div>
      {enabled && <SettingsRow id="device-platform-support" title={t("settings.deviceSettings.platformTitle")} status={<div className="space-y-2">{platformRow(t("settings.deviceSettings.iosSimulators"), platformSetupStatus(state, "ios").ready, iosCount)}{platformRow(t("settings.deviceSettings.androidDevices"), platformSetupStatus(state, "android").ready, androidCount)}<div className="flex items-center justify-between gap-3"><span className="flex items-center gap-2"><SmartphoneIcon className="size-3.5 shrink-0" />{t("settings.deviceSettings.physicalApple")}</span>{badge(physicalCount ? t("settings.deviceSettings.connected", { count: physicalCount }) : physicalLoadState === "ready" && state.hostStatus === "ready" ? t("settings.deviceSettings.physicalReady") : t("settings.deviceSettings.notDetected"), physicalLoadState === "ready" && state.hostStatus === "ready", physicalLoadState === "error")}</div></div>}
        control={<div className="flex flex-wrap gap-2"><Button size="sm" variant="outline" disabled={busy || pending !== null} onClick={refreshAll}><RefreshCwIcon className="size-3.5 shrink-0" />{pending === "check" ? t("settings.deviceSettings.checking") : t("settings.deviceSettings.refresh")}</Button><Button size="sm" className="bg-foreground text-background hover:bg-foreground/90 border-foreground" disabled={source.remote || !canConfigure || !enabled || busy || pending !== null} onClick={() => openModal("apple")}><PlusIcon className="size-3.5 shrink-0" />{t("settings.deviceSettings.connectPhysical")}</Button></div>} />}
      {enabled && (
        <div data-physical-devices-list="" className="border-t border-border/60">
          {physicalDevices.length > 0 ? (
            <div>
              <p className="px-3 pt-3 pb-1 text-xs font-medium text-muted-foreground sm:px-4">
                {t("settings.deviceSettings.physicalDevicesHeading", { count: physicalDevices.length })}
              </p>
              <div className="divide-y divide-border/50">
                {physicalDevices.map((device) => {
                  const metaParts = [device.model, device.osVersion].filter((part): part is string => Boolean(part));
                  const transportLabel =
                    device.transport === "wifi"
                      ? t("settings.deviceSettings.transportWifi")
                      : device.transport === "usb"
                        ? t("settings.deviceSettings.transportUsb")
                        : null;
                  const modalTab = device.platform === "ios" ? "apple" : "android";
                  const actionLabel =
                    device.pairedWifi || device.allowControl !== null || device.platform === "android"
                      ? t("settings.deviceSettings.manageDevice")
                      : t("deviceAuth.connect");
                  return (
                    <div
                      key={device.id}
                      data-physical-device={device.id}
                      data-physical-device-platform={device.platform}
                      className="flex flex-wrap items-center justify-between gap-3 px-3 py-2.5 sm:px-4"
                    >
                      <div className="flex min-w-0 flex-1 items-start gap-2.5">
                        <SmartphoneIcon aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
                        <div className="min-w-0 flex-1 space-y-0.5">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="truncate text-sm font-medium text-foreground">{device.name}</span>
                            {transportLabel ? (
                              <span
                                data-physical-device-transport={device.transport ?? undefined}
                                className="inline-flex items-center rounded-md bg-muted px-1.5 py-0.5 text-xs font-medium leading-none text-muted-foreground"
                              >
                                {transportLabel}
                              </span>
                            ) : null}
                          </div>
                          <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-xs text-muted-foreground">
                            {metaParts.length > 0 ? <span>{metaParts.join(" · ")}</span> : null}
                            {deviceReadinessBadge(device)}
                          </div>
                        </div>
                      </div>
                      <div className="flex flex-wrap gap-2">
                      <Button
                        size="sm"
                        variant="outline"
                        disabled={source.remote || !canConfigure || busy || pending !== null}
                        onClick={() => openModal(modalTab, device.id)}
                      >
                        {actionLabel}
                      </Button>
                      {canToggleControl(device) && <Button size="sm" variant="outline" disabled={!canConfigure || busy || pending !== null || controlPending !== null} onClick={() => void toggleControl(device)}>{t(device.allowControl ? "deviceUi.controlOn" : "deviceUi.controlOff")}</Button>}
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          ) : physicalLoadState === "loading" ? (
            <p role="status" data-physical-devices-loading="" className="px-3 py-2.5 text-xs text-muted-foreground sm:px-4">
              {t("settings.deviceSettings.scanningPhysical")}
            </p>
          ) : physicalLoadState === "error" ? (
            <div data-physical-devices-error="" className="flex flex-wrap items-center justify-between gap-2 px-3 py-2.5 text-xs text-muted-foreground sm:px-4">
              <div className="min-w-0 flex-1 space-y-1">
                <span className="flex items-center gap-1.5">
                  <CircleAlertIcon className="size-3.5 shrink-0" />
                  {t("settings.deviceSettings.physicalScanUnavailable")}
                </span>
                <p data-physical-recovery={physicalRecovery ?? "retry"} className="pl-5">
                  {physicalRecovery === "usbmuxd_unreachable"
                    ? source.remote && source.machineLabel
                      ? t("settings.deviceSettings.physicalRecoveryUsbmuxdRemote", { machine: source.machineLabel })
                      : t("settings.deviceSettings.physicalRecoveryUsbmuxd")
                    : t("settings.deviceSettings.physicalRecoveryRetry")}
                </p>
              </div>
              <Button size="sm" variant="outline" disabled={busy || pending !== null} onClick={() => void refreshPhysical()}>
                {t("settings.deviceSettings.refresh")}
              </Button>
            </div>
          ) : (
            <p data-physical-devices-empty="" className="px-3 py-2.5 text-xs text-muted-foreground sm:px-4">
              {t("settings.deviceSettings.noPhysicalDevices")}
            </p>
          )}
        </div>
      )}
      {saveError && <p role="alert" className="px-3 pb-3 text-xs text-destructive sm:px-4">{t("settings.deviceSettings.saveFailed", { error: saveError })}</p>}
    </SettingsSection>
    <SettingsSection title={t("settings.deviceSettings.agentCardTitle")}>
      <SettingsRow id="device-block-sensitive-apps" title={t("settings.deviceSettings.blockSensitiveAppsTitle")} description={t("settings.deviceSettings.blockSensitiveAppsDescription")} status={badge(blockSensitiveApps ? t("settings.deviceSettings.blockSensitiveAppsOn") : t("settings.deviceSettings.blockSensitiveAppsOff"), blockSensitiveApps)} control={<Switch className="relative before:absolute before:inset-1/2 before:size-6 before:-translate-x-1/2 before:-translate-y-1/2" checked={blockSensitiveApps} disabled={!canConfigure || !enabled || busy || pending !== null} aria-label={t("settings.deviceSettings.blockSensitiveAppsTitle")} onCheckedChange={(checked) => void update("sensitive", { blockSensitiveApps: Boolean(checked) })} />} />
      <SettingsRow id="device-phone-secure-screen-curtain" title={t("settings.deviceSettings.phoneSecureScreenCurtainTitle")} description={t("settings.deviceSettings.phoneSecureScreenCurtainDescription")} status={badge(secureScreenCurtain ? t("settings.deviceSettings.phoneSecureScreenCurtainOn") : t("settings.deviceSettings.phoneSecureScreenCurtainOff"), secureScreenCurtain)} control={<Switch className="relative before:absolute before:inset-1/2 before:size-6 before:-translate-x-1/2 before:-translate-y-1/2" checked={secureScreenCurtain} disabled={!canConfigure || !enabled || busy || pending !== null} aria-label={t("settings.deviceSettings.phoneSecureScreenCurtainTitle")} onCheckedChange={(checked) => void update("curtain", { phoneSecureScreenCurtain: Boolean(checked) })} />} />
      <SettingsRow title={t("settings.deviceSettings.autoReclaim")} description={t("settings.deviceSettings.autoReclaimNote")} status={badge(t("settings.deviceSettings.ready"), true)} />
      {overrides.length ? <div id="device-project-overrides" tabIndex={-1}><p className="px-3 pt-3 text-xs font-medium sm:px-4">{t("settings.deviceSettings.overridesTitle")}</p>{overrides.map(([projectId, allowed]) => <SettingsRow key={projectId} data-device-project-override={projectId} title={projectTitles[projectId] ?? t("settings.deviceSettings.unknownProject", { id: projectId })} description={allowed ? t("settings.deviceSettings.overrideAllowed") : t("settings.deviceSettings.overrideBlocked")} control={<Button size="sm" variant="outline" disabled={!canConfigure || pending !== null} onClick={() => void update(`project:${projectId}`, { projectAgentAccess: { [projectId]: allowed && state.agentAccessEnabled ? false : null } })}>{allowed ? t("settings.deviceSettings.revoke") : t("settings.deviceSettings.useMachineSetting")}</Button>} />)}</div> : null}
    </SettingsSection>
    <SettingsSection hideTitle title={t("settings.deviceSettings.diagnosticsTitle")}><Collapsible defaultOpen={false}><CollapsibleTrigger className="group flex w-full items-center justify-between gap-3 px-4 py-3 text-left"><span><span className="block text-sm font-medium">{t("settings.deviceSettings.diagnosticsTitle")}</span><span className="text-xs text-muted-foreground">{t("settings.deviceSettings.diagnosticsSummary")}</span></span><ChevronDownIcon className="size-4 shrink-0 transition-transform group-data-[panel-open]:rotate-180" /></CollapsibleTrigger><CollapsiblePanel className="space-y-3 px-4 pb-4 text-xs"><h3 className="font-medium">{t("settings.deviceSettings.toolVersions")}</h3>{state.hosts.map((host) => <pre key={host.id} className="overflow-x-auto whitespace-pre-wrap break-words rounded-md bg-muted p-3 font-mono"><code>{host.label}: {JSON.stringify(formatVisibleHostTools(host.tools), null, 2)}</code></pre>)}<h3 className="font-medium">{t("settings.deviceSettings.hostDiagnostics")}</h3>{Object.keys(state.hostStatuses).length === 0 && <p>{t("settings.deviceSettings.noDiagnostics")}</p>}<DeviceHostDiagnostics hosts={state.hosts} hostStatuses={state.hostStatuses} />{source.remote ? null : <DeviceHostUpdates state={state} environmentId={environmentId} />}<h3 className="font-medium">{t("settings.deviceSettings.errors")}</h3><pre className="overflow-x-auto whitespace-pre-wrap break-words rounded-md bg-muted p-3 font-mono"><code>{JSON.stringify(state.hostStatuses, null, 2)}</code></pre></CollapsiblePanel></Collapsible></SettingsSection>
    {source.remote ? null : <DeviceAuthModal key={modal.seq} open={modal.open} onOpenChange={handleModalOpenChange} environmentId={environmentId} state={state} canConfigure={canConfigure} initialTab={modal.tab} {...(modal.deviceId !== undefined ? { initialDeviceId: modal.deviceId } : {})} />}
  </>;
}
