// Adapted from v1 apps/web/src/components/device/DevicePanel.tsx @ 916b5ccc1b2:
// Supports iOS simulators, Android emulators, and physical iOS/Android devices,
// adds a safe 2-step Erase simulator action for iOS simulators only (never creating
// simulators), and keeps devices docked (GOAT 2 has no mini player).
import { useWebT } from "~/seam/goat2/device/webI18n";
import { DeviceHostUpdates } from "./DeviceHostUpdates";
import { AuthSettingsWriteScope } from "@goat2/contracts";
import type {
  DevicePlatform,
  DeviceServiceState,
  DeviceSummary,
  ScopedThreadRef,
} from "@goat2/contracts";
import {
  ArrowUpRightIcon as ArrowUpRight,
  CircleAlertIcon as CircleAlert,
  PlayIcon as Play,
  SmartphoneIcon as Smartphone,
  SquareIcon as Square,
  TrashIcon as Trash,
  XIcon as X,
} from "~/components/solar";
import { type Dispatch, type ReactNode, type SetStateAction, useState } from "react";
import { useAtomMount } from "@effect/atom-react";
import { useNavigate } from "@tanstack/react-router";

import {
  selectThreadRightPanelState,
  useRightPanelStore,
  type RightPanelSurface,
} from "~/rightPanelStore";
import { Button } from "~/components/ui/button";
import { DiscoveryList } from "~/components/ui/discovery-list";
import { Dialog } from "~/components/ui/dialog";
import { WizardPopup } from "~/components/ui/wizard";
import { Spinner } from "~/components/ui/spinner";
import { Switch } from "~/components/ui/switch";
import { toastManager } from "~/components/ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";
import { cn } from "~/lib/utils";
import { focusPanelTerminalAfterClose } from "~/lib/terminalFocus";
import {
  deviceEnvironment,
  deviceHostProbeAtom,
  NO_DEVICE_PROBE_ATOM,
  readProjectAgentAccess,
  readDevicePhysicalMeta,
  useDeviceState,
  useThreadDeviceProjectId,
} from "~/state/device";
import { formatEnvironmentQueryError } from "~/state/query";
import { useEnvironmentScope } from "~/state/session";
import { useAtomCommand } from "~/state/use-atom-command";
import { DeviceLoadingView } from "./DeviceLoadingView";
import { DEVICE_MODEL_SOURCES_URL } from "./deviceModels";
import { DeviceOwnership } from "./DeviceOwnership";
import { DeviceSetup, deviceHubReadiness, incompleteListings } from "./DeviceSetup";
import { DeviceWorkspace } from "./DeviceWorkspace";
import { PreviewPanelShell, type PreviewPanelMode } from "../preview/PreviewPanelShell";
import { DeviceRuntimeAuthCard } from "../../seam/goat2/device/DeviceAuthModal";

const platformLabelKey = (platform: DevicePlatform, devices: readonly DeviceSummary[]) =>
  platform === "ios"
    ? devices.some((device) => device.physical) ? "deviceUi.iosDevices" : "deviceUi.iosSimulators"
    : devices.some((device) => device.physical)
      ? "deviceUi.androidDevices"
      : "deviceUi.androidEmulators";

const deviceKey = (device: Pick<DeviceSummary, "hostId" | "id">) =>
  `${device.hostId}\u0000${device.id}`;

// React Compiler cannot compile a component holding try/finally, so the pending key is cleared in this module function.
async function runPendingPhysicalAction(
  key: string,
  action: () => Promise<void>,
  setPhysicalPending: Dispatch<SetStateAction<ReadonlySet<string>>>,
): Promise<void> {
  setPhysicalPending((current) => new Set(current).add(key));
  try {
    await action();
  } finally {
    setPhysicalPending((current) => { const next = new Set(current); next.delete(key); return next; });
  }
}

export function DevicePanel(props: {
  readonly mode: PreviewPanelMode;
  readonly threadRef: ScopedThreadRef;
  readonly surface: Extract<RightPanelSurface, { kind: "device" }>;
  readonly visible: boolean;
  readonly onDismissSetup: () => void;
}) {
  const t = useWebT();
  const { environmentId, threadId } = props.threadRef;
  const { state, loaded, error: stateError, refresh: refreshState } = useDeviceState(environmentId);
  const list = useAtomCommand(deviceEnvironment.list, { reportFailure: false });
  const configure = useAtomCommand(deviceEnvironment.configure, { reportFailure: false });
  const open = useAtomCommand(deviceEnvironment.open);
  const close = useAtomCommand(deviceEnvironment.close);
  const shutdown = useAtomCommand(deviceEnvironment.shutdown, { reportFailure: false });
  const erase = useAtomCommand(deviceEnvironment.erase, { reportFailure: false });
  const disconnect = useAtomCommand(deviceEnvironment.adbDisconnect, { reportFailure: false });
  const controlMode = useAtomCommand(deviceEnvironment.physicalControlMode, { reportFailure: false });
  const pause = useAtomCommand(deviceEnvironment.physicalPause, { reportFailure: false });
  const resume = useAtomCommand(deviceEnvironment.physicalResume, { reportFailure: false });
  const resumeAndroid = useAtomCommand(deviceEnvironment.androidResume, { reportFailure: false });
  const androidControlMode = useAtomCommand(deviceEnvironment.androidControlMode, { reportFailure: false });
  const resumeDevice = useAtomCommand(deviceEnvironment.resume, { reportFailure: false });
  const canConfigure = useEnvironmentScope(environmentId, AuthSettingsWriteScope);
  const [runtimeAuthPending, setRuntimeAuthPending] = useState<"resume" | "takeover" | "stop" | null>(null);
  const [runtimeAuthError, setRuntimeAuthError] = useState<string | null>(null);
  const navigate = useNavigate();
  const [configuringAgentAccess, setConfiguringAgentAccess] = useState(false);
  const threadProjectId = useThreadDeviceProjectId(threadId);
  const projectOverrides = readProjectAgentAccess(state);
  const projectOverride = threadProjectId ? projectOverrides[threadProjectId] : undefined;
  const effectiveAgentAccess = projectOverride ?? state.agentAccessEnabled;
  const activeProjectGrantIds = Object.entries(projectOverrides)
    .filter(([, allowed]) => allowed)
    .map(([pid]) => pid);
  // The panel stays mounted across thread switches, so an in-flight open or
  // power-off is tagged with the thread it belongs to and only shown there.
  const scope = `${environmentId}\u0000${threadId}`;
  const [operation, setOperation] = useState<{
    readonly scope: string;
    readonly pending: DeviceSummary | null;
    readonly error: string | null;
  } | null>(null);
  const pendingDevice = operation?.scope === scope ? operation.pending : null;
  const operationError = operation?.scope === scope ? operation.error : null;
  const pendingDeviceKey = pendingDevice ? deviceKey(pendingDevice) : null;
  // Power-offs and erases act on the environment, not the thread, so they outlive thread switches.
  const [stopping, setStopping] = useState<ReadonlySet<string>>(() => new Set());
  const [erasing, setErasing] = useState<ReadonlySet<string>>(() => new Set());
  const [physicalPending, setPhysicalPending] = useState<ReadonlySet<string>>(() => new Set());
  const runPhysicalAction = (device: DeviceSummary, action: () => Promise<void>) =>
    runPendingPhysicalAction(deviceKey(device), action, setPhysicalPending);
  const [confirmEraseKey, setConfirmEraseKey] = useState<string | null>(null);
  const [stopErrors, setStopErrors] = useState<Readonly<Record<string, string>>>({});
  const stopError = stopErrors[environmentId];
  const setStopError = (message: string | undefined) =>
    setStopErrors((current) => {
      const next = { ...current };
      if (message === undefined) delete next[environmentId];
      else next[environmentId] = message;
      return next;
    });
  const stoppingKey = (device: DeviceSummary) => `${environmentId}\u0000${deviceKey(device)}`;
  const isStopping = (device: DeviceSummary) => stopping.has(stoppingKey(device));
  const isErasing = (device: DeviceSummary) => erasing.has(stoppingKey(device));

  const hostDisabled = state.hostStatus === "disabled";

  useAtomMount(
    props.visible && loaded && !hostDisabled
      ? deviceHostProbeAtom(environmentId)
      : NO_DEVICE_PROBE_ATOM,
  );

  const sessions = state.sessions.filter((session) => session.threadId === threadId);
  const activeSession = props.surface.target
    ? sessions.find(
        (session) =>
          session.deviceId === props.surface.target?.deviceId &&
          session.hostId === props.surface.target.hostId,
      )
    : undefined;
  const activeDevice = activeSession
    ? state.devices.find(
        (device) => device.hostId === activeSession.hostId && device.id === activeSession.deviceId,
      )
    : undefined;
  const matchesThreadWaitAuth = (device: DeviceSummary) => {
    const auth = readDevicePhysicalMeta(device).waitAuth;
    return auth !== null && (auth.threadId === undefined || auth.threadId === threadId);
  };
  const waitAuthDevice =
    (activeDevice && matchesThreadWaitAuth(activeDevice) ? activeDevice : undefined) ??
    state.devices.find(
      (device) =>
        sessions.some((session) => session.hostId === device.hostId && session.deviceId === device.id) &&
        matchesThreadWaitAuth(device),
    );
  const waitAuthMeta = waitAuthDevice ? readDevicePhysicalMeta(waitAuthDevice) : null;
  const waitAuthKey =
    waitAuthDevice && waitAuthMeta?.waitAuth
      ? `${deviceKey(waitAuthDevice)}\u0000${waitAuthMeta.waitAuth.threadId ?? threadId}\u0000${waitAuthMeta.waitAuth.reason}`
      : null;
  const waitAuthReason = waitAuthMeta?.waitAuth?.reason;
  // The dismissal lives in DismissibleAuthPrompt keyed by waitAuthKey: a changed request, or the same request
  // returning after it cleared, mounts a fresh prompt, so no state is reset during render or in an effect.

  const grouped = groupDevices(state);
  const stoppable = state.devices.filter(
    (device) => device.booted && !device.physical,
  );

  const startOperation = (pending: DeviceSummary | null) => {
    const started = { scope, pending, error: null };
    setOperation(started);
    // Returning to the same thread can start a newer operation before this one settles.
    return (error: string | null) =>
      setOperation((current) =>
        current === started ? { ...started, pending: null, error } : current,
      );
  };

  const selectDevice = async (value: string) => {
    const device = state.devices.find((candidate) => deviceKey(candidate) === value);
    if (!device) return;
    setConfirmEraseKey(null);
    const settleOperation = startOperation(device);
    const result = await open({
      environmentId,
      input: {
        threadId,
        hostId: device.hostId,
        deviceId: device.id,
        platform: device.platform,
      },
    });
    if (result._tag === "Failure") settleOperation(formatEnvironmentQueryError(result.cause));
    else {
      // The server opened the device for the starting thread, so its tab opens there.
      useRightPanelStore.getState().openDevice(props.threadRef, {
        hostId: result.value.hostId,
        deviceId: result.value.deviceId,
        platform: device.platform,
        name: device.name,
      });
      settleOperation(null);
    }
  };

  const stopDevices = async (devices: readonly DeviceSummary[]) => {
    setStopError(undefined);
    setConfirmEraseKey(null);
    setStopping((current) => new Set([...current, ...devices.map(stoppingKey)]));
    const results = await Promise.all(
      devices.map((device) =>
        shutdown({
          environmentId,
          input: { hostId: device.hostId, deviceId: device.id, platform: device.platform },
        }).finally(() =>
          setStopping((current) => {
            const next = new Set(current);
            next.delete(stoppingKey(device));
            return next;
          }),
        ),
      ),
    );
    const failure = results.find((result) => result._tag === "Failure");
    if (failure?._tag === "Failure") setStopError(formatEnvironmentQueryError(failure.cause));
  };

  const toggleAgentAccess = async (checked: boolean) => {
    setConfiguringAgentAccess(true);
    setStopError(undefined);
    const input = threadProjectId
      ? { projectAgentAccess: { [threadProjectId]: checked } }
      : { agentAccessEnabled: checked };
    const result = await configure({
      environmentId,
      input,
    }).finally(() => setConfiguringAgentAccess(false));
    if (result._tag === "Failure") setStopError(formatEnvironmentQueryError(result.cause));
  };

  const revokeAllProjectGrants = async () => {
    if (activeProjectGrantIds.length === 0) return;
    setConfiguringAgentAccess(true);
    setStopError(undefined);
    const clearMap: Record<string, null> = {};
    for (const pid of activeProjectGrantIds) clearMap[pid] = null;
    const result = await configure({
      environmentId,
      input: { agentAccessEnabled: false, projectAgentAccess: clearMap },
    }).finally(() => setConfiguringAgentAccess(false));
    if (result._tag === "Failure") setStopError(formatEnvironmentQueryError(result.cause));
  };

  const eraseDevice = async (device: DeviceSummary) => {
    if (device.physical || device.platform !== "ios") return;
    setStopError(undefined);
    setConfirmEraseKey(null);
    const key = stoppingKey(device);
    setErasing((current) => new Set([...current, key]));
    const result = await erase({
      environmentId,
      input: { hostId: device.hostId, deviceId: device.id },
    }).finally(() =>
      setErasing((current) => {
        const next = new Set(current);
        next.delete(key);
        return next;
      }),
    );
    if (result._tag === "Failure") setStopError(formatEnvironmentQueryError(result.cause));
  };

  const closeSurface = () => {
    const store = useRightPanelStore.getState();
    const { activeSurfaceId } = selectThreadRightPanelState(store.byThreadKey, props.threadRef);
    store.closeSurface(props.threadRef, props.surface.id);
    focusPanelTerminalAfterClose(props.threadRef, activeSurfaceId);
  };

  const closeActive = (powerOff: boolean) => {
    if (!powerOff) {
      closeSurface();
      return;
    }
    if (!activeSession) return;
    const settleOperation = startOperation(null);
    void close({
      environmentId,
      input: {
        threadId,
        hostId: activeSession.hostId,
        deviceId: activeSession.deviceId,
        shutdown: powerOff && activeDevice?.physical !== true,
      },
    }).then((result) => {
      if (result._tag === "Failure") settleOperation(formatEnvironmentQueryError(result.cause));
      else closeSurface();
    });
  };

  const bootingDevices =
    state.bootingDevices?.filter((device) => device.threadId === threadId) ?? [];
  const { ready: hostReady, busy: hostBusy } = deviceHubReadiness(state);
  const loading = !activeDevice && (pendingDevice !== null || hostBusy || !loaded);
  // Without a first snapshot a failed subscription never settles on its own.
  const loadError = loaded ? null : stateError;
  const diagnostics = state.hosts.flatMap((host) => {
    const status = state.hostStatuses[host.id];
    const detail = status?.detail ?? (host.kind === "local" ? state.hostStatusDetail : undefined);
    const incomplete = incompleteListings(status);
    return (detail || incomplete.length > 0) && (status?.status ?? state.hostStatus) === "ready"
      ? [
          {
            hostId: host.id,
            label: host.label,
            detail: detail?.trim() ? detail : t("deviceUi.discovery"),
            incomplete,
          },
        ]
      : [];
  });

  if (loaded && (hostDisabled || (!state.onboardingCompleted && !state.devices.some((device) => device.physical) && sessions.length === 0))) {
    return (
      <Dialog
        open={props.visible}
        onOpenChange={(isOpen) => {
          if (!isOpen) props.onDismissSetup();
        }}
      >
        <WizardPopup>
          <DeviceSetup environmentId={environmentId} state={state} />
        </WizardPopup>
      </Dialog>
    );
  }

  return (
    <PreviewPanelShell mode="embedded">
      <div
        className="relative flex min-h-0 flex-1 flex-col [html:lang(ko)_&]:break-keep"
        data-model-sources={DEVICE_MODEL_SOURCES_URL}
      >
        <div
          className={cn(
            "shrink-0 bg-background",
            loading && "absolute inset-x-0 top-0 z-10 max-h-[40%] overflow-y-auto",
          )}
        >
          <div hidden={!!activeDevice}>
            {diagnostics.map((diagnostic) => (
              <DeviceDiscoveryWarning
                key={`${environmentId}\u0000${diagnostic.hostId}\u0000${diagnostic.detail}`}
                label={diagnostic.label}
                detail={diagnostic.detail}
                incomplete={diagnostic.incomplete}
              />
            ))}
          </div>
          <DeviceHostUpdates state={state} environmentId={environmentId} />
          {bootingDevices.length > 0 ? (
            <div role="status" className="border-b px-3 py-2 text-xs text-muted-foreground">
              Starting {bootingDevices.map((device) => device.name).join(", ")}… This can take a
              minute.
            </div>
          ) : null}
          {operationError ? (
            <DeviceNotice tone="error" onDismiss={() => setOperation(null)}>
              {operationError}
            </DeviceNotice>
          ) : null}
          {stopError !== undefined ? (
            <DeviceNotice tone="error" onDismiss={() => setStopError(undefined)}>
              {stopError}
            </DeviceNotice>
          ) : null}
          {waitAuthDevice && waitAuthMeta && waitAuthReason !== undefined && waitAuthKey ? (
            <DismissibleAuthPrompt key={waitAuthKey} reopenLabel={t("deviceUi.reopenAuth", { device: waitAuthDevice.name })}>
              {(dismiss) => (
            <div className="border-b p-3">
              <DeviceRuntimeAuthCard
                deviceName={waitAuthDevice.name}
                platform={waitAuthDevice.platform}
                transport={waitAuthMeta.transport}
                reason={waitAuthReason}
                canOperate={canConfigure}
                pendingAction={runtimeAuthPending}
                error={runtimeAuthError}
                onDismiss={dismiss}
                onResume={async () => {
                  setRuntimeAuthPending("resume");
                  setRuntimeAuthError(null);
                  const result = await (waitAuthDevice.platform === "android"
                    ? list({ environmentId, input: {} })
                    : resume({ environmentId, input: { udid: waitAuthDevice.id } })).finally(() =>
                    setRuntimeAuthPending(null),
                  );
                  if (result._tag === "Failure") setRuntimeAuthError(formatEnvironmentQueryError(result.cause));
                }}
                onTakeOver={async () => {
                  if (waitAuthDevice.platform === "android") {
                    setRuntimeAuthError(t("deviceUi.androidTakeoverUnavailable"));
                    return;
                  }
                  setRuntimeAuthPending("takeover");
                  setRuntimeAuthError(null);
                  const result = await pause({ environmentId, input: { udid: waitAuthDevice.id } }).finally(() =>
                    setRuntimeAuthPending(null),
                  );
                  if (result._tag === "Failure") setRuntimeAuthError(formatEnvironmentQueryError(result.cause));
                }}
                onStop={async () => {
                  setRuntimeAuthPending("stop");
                  setRuntimeAuthError(null);
                  const result = await close({
                    environmentId,
                    input: { threadId, hostId: waitAuthDevice.hostId, deviceId: waitAuthDevice.id, shutdown: false },
                  }).finally(() => setRuntimeAuthPending(null));
                  if (result._tag === "Failure") setRuntimeAuthError(formatEnvironmentQueryError(result.cause));
                  else closeSurface();
                }}
              />
            </div>
              )}
            </DismissibleAuthPrompt>
          ) : null}
          {loaded && !activeDevice ? (
            <div className="flex flex-wrap items-center justify-between gap-2 border-b px-3 py-1.5 text-xs">
              <div className="flex min-w-0 items-center gap-2">
                <span className="font-medium text-foreground">
                  {threadProjectId
                    ? projectOverride !== undefined
                      ? t("deviceUi.projectOverride")
                      : t("deviceUi.projectAccess")
                    : t("deviceUi.agentAccess")}
                </span>
                {!effectiveAgentAccess && activeProjectGrantIds.length > 0 ? (
                  <span className="text-muted-foreground">
                    · {activeProjectGrantIds.length === 1
                      ? t("deviceUi.projectGrantOne")
                      : t("deviceUi.projectGrantMany", { count: activeProjectGrantIds.length })}
                  </span>
                ) : null}
              </div>
              <div className="flex items-center gap-2">
                {/* GOAT 2: the Settings page the host's refusal names (Settings → Devices). */}
                <Button
                  variant="ghost"
                  size="xs"
                  onClick={() => void navigate({ to: "/settings/devices" })}
                >
                  {t("deviceUi.deviceSettings")}
                  <ArrowUpRight className="size-3" />
                </Button>
                {activeProjectGrantIds.length > 0 ? (
                  <Button
                    variant="ghost"
                    size="xs"
                    disabled={!canConfigure || configuringAgentAccess}
                    onClick={() => void revokeAllProjectGrants()}
                  >
                    {t("deviceUi.revokeGrants")}
                  </Button>
                ) : null}
                <Switch
                  className="relative before:absolute before:inset-1/2 before:size-6 before:-translate-x-1/2 before:-translate-y-1/2"
                  checked={effectiveAgentAccess}
                  disabled={!canConfigure || configuringAgentAccess}
                  aria-label={t("deviceUi.agentAccess")}
                  onCheckedChange={(checked) => void toggleAgentAccess(checked)}
                />
              </div>
            </div>
          ) : null}
        </div>
        <div className="@container relative flex min-h-0 flex-1">
          {activeDevice && activeSession ? (
            <DeviceWorkspace
              key={`${environmentId}\u0000${deviceKey(activeDevice)}`}
              environmentId={environmentId}
              device={activeDevice}
              hostKind={state.hosts.find((host) => host.id === activeDevice.hostId)?.kind}
              hostLabel={
                state.hosts.find((host) => host.id === activeDevice.hostId)?.label ?? "Device host"
              }
              hostDiagnostics={diagnostics.find(({ hostId }) => hostId === activeDevice.hostId)?.detail}
              visible={props.visible}
              onOpenSettings={() => void navigate({ to: "/settings/devices" })}
              onClose={() => closeActive(false)}
              onPowerOff={() => closeActive(true)}
            />
          ) : loading ? (
            <DeviceLoadingView
              name={pendingDevice?.name ?? "Devices"}
              description={
                pendingDevice
                  ? `${state.hosts.find((host) => host.id === pendingDevice.hostId)?.label ?? "Device host"} · ${pendingDevice.version}`
                  : ""
              }
              stage="opening"
              message={
                loadError ??
                (pendingDevice
                  ? pendingDevice.booted
                    ? "Opening device…"
                    : "Starting device…"
                  : state.hostStatus === "installing"
                    ? t("settings.deviceSettings.checking")
                    : "Finding devices…")
              }
              error={loadError !== null}
            >
              {loadError !== null ? (
                <Button size="sm" variant="outline" onClick={refreshState}>
                  Retry
                </Button>
              ) : null}
            </DeviceLoadingView>
          ) : (
            <div className="scrollbar-gutter-both flex size-full flex-col overflow-y-auto px-5 py-8 text-sm text-muted-foreground">
              <div
                className={cn(
                  "mx-auto flex w-full max-w-xl flex-col gap-6",
                  grouped.length === 0 && "my-auto items-center text-center",
                )}
              >
                {grouped.length === 0 ? (
                  <>
                    <Smartphone className="size-6 opacity-60" />
                    <p
                      className="max-h-32 w-full max-w-sm overflow-y-auto whitespace-pre-line break-words"
                      tabIndex={state.hostStatus === "failed" ? 0 : undefined}
                    >
                      {state.hostStatus === "failed"
                        ? state.hostStatusDetail?.trim() || t("settings.deviceSettings.attention")
                        : "No simulators, emulators, or connected physical devices were found."}
                    </p>
                  </>
                ) : null}
                {hostReady && grouped.length > 0 ? (
                  <div className="w-full space-y-6 text-left">
                    {grouped.map((group) => (
                      <section key={group.platform} className="space-y-3">
                        <div className="flex items-center gap-2 text-sm text-muted-foreground">
                          <Smartphone className="size-4 shrink-0" />
                          <h3 className="font-medium">
                            {t(platformLabelKey(group.platform, group.devices))}
                          </h3>
                        </div>
                        <DiscoveryList>
                          {group.devices.map((device) => {
                            const key = deviceKey(device);
                            const meta = readDevicePhysicalMeta(device);
                            const busyRow =
                              isStopping(device) || isErasing(device) || pendingDeviceKey === key;
                            const confirmingErase = confirmEraseKey === key;
                            return (
                              <div key={key} className="flex flex-wrap items-center gap-3 px-3 py-3">
                                <span className="grid size-8 shrink-0 place-items-center rounded-md border border-border/60">
                                  <Smartphone className="size-4" />
                                </span>
                                <div className="flex min-w-0 flex-1 basis-[calc(100%-3rem)] flex-col @[440px]:basis-auto">
                                  <span className="truncate text-sm font-medium text-foreground">
                                    {device.name}
                                  </span>
                                  <span className="truncate text-xs text-muted-foreground">
                                    {`${state.hosts.find((host) => host.id === device.hostId)?.label ?? "This machine"} · ${device.version} · ${t(device.booted ? "deviceUi.running" : "deviceUi.stopped")}`}
                                  </span>
                                  {device.physical ? <span className="inline-flex self-start items-center gap-1 rounded-full border px-2 py-0.5 text-xs">{t("deviceUi.physical")}{meta.transport ? ` · ${meta.transport === "usb" ? "USB" : "Wi-Fi"}` : ""}{meta.paused === true ? ` · ${t("settings.deviceSettings.devicePaused")}` : ""}</span> : meta.paused === true ? <span className="inline-flex self-start items-center gap-1 rounded-full border px-2 py-0.5 text-xs">{t("settings.deviceSettings.devicePaused")}</span> : null}
                                  <DeviceOwnership
                                    environmentId={environmentId}
                                    threadId={threadId}
                                    state={state}
                                    device={device}
                                  />
                                </div>
                                {confirmingErase ? (
                                  <div className="flex items-center gap-1.5">
                                    <Button
                                      variant="destructive-outline"
                                      size="sm"
                                      disabled={busyRow}
                                      aria-label={`Confirm erase ${device.name}`}
                                      onClick={() => void eraseDevice(device)}
                                    >
                                      Erase
                                    </Button>
                                    <Button
                                      variant="ghost"
                                      size="sm"
                                      onClick={() => setConfirmEraseKey(null)}
                                    >
                                      Cancel
                                    </Button>
                                  </div>
                                ) : (
                                  <>
                                    {!device.physical && meta.paused === true ? (
                                      <Button
                                        variant="outline"
                                        size="sm"
                                        disabled={!canConfigure || busyRow || physicalPending.has(key)}
                                        onClick={() =>
                                          void runPhysicalAction(device, async () => {
                                            const result = await resumeDevice({
                                              environmentId,
                                              input: { deviceId: device.id, hostId: device.hostId },
                                            });
                                            if (result._tag === "Failure") {
                                              toastManager.add({
                                                type: "error",
                                                title: t("deviceUi.resumeFailed", { device: device.name }),
                                                description: formatEnvironmentQueryError(result.cause),
                                              });
                                            }
                                          })
                                        }
                                      >
                                        {t("deviceUi.resume")}
                                      </Button>
                                    ) : null}
                                    {device.physical && device.platform === "android" && meta.paused === true ? (
                                      <Button
                                        variant="outline"
                                        size="sm"
                                        disabled={!canConfigure || busyRow || physicalPending.has(key)}
                                        onClick={() =>
                                          void runPhysicalAction(device, async () => {
                                            const result = await resumeAndroid({
                                              environmentId,
                                              input: { serial: device.id, hostId: device.hostId },
                                            });
                                            if (result._tag === "Failure") {
                                              toastManager.add({
                                                type: "error",
                                                title: t("deviceUi.resumeFailed", { device: device.name }),
                                                description: formatEnvironmentQueryError(result.cause),
                                              });
                                            }
                                          })
                                        }
                                      >
                                        {t("deviceUi.resume")}
                                      </Button>
                                    ) : null}
                                    {meta.wirelessAdb ? (
                                      <Button variant="outline" size="sm" disabled={!canConfigure || busyRow || physicalPending.has(key)} onClick={() => void runPhysicalAction(device, async () => { const result = await disconnect({ environmentId, input: { address: device.id } }); if (result._tag === "Failure") setStopError(formatEnvironmentQueryError(result.cause)); })}>{t("deviceUi.disconnect")}</Button>
                                    ) : null}
                                    {device.physical && device.platform === "ios" && meta.allowControl !== null ? (
                                      <Button
                                        variant="outline"
                                        size="sm"
                                        disabled={!canConfigure || busyRow || physicalPending.has(key)}
                                        onClick={() =>
                                          void runPhysicalAction(device, async () => {
                                            const result = await controlMode({
                                              environmentId,
                                              input: { udid: device.id, allowControl: !meta.allowControl },
                                            });
                                            if (result._tag === "Failure") setStopError(formatEnvironmentQueryError(result.cause));
                                          })
                                        }
                                      >
                                        {t(meta.allowControl ? "deviceUi.controlOn" : "deviceUi.controlOff")}
                                      </Button>
                                    ) : null}
                                    {device.physical && device.platform === "android" && meta.allowControl !== null ? (
                                      <Button
                                        variant="outline"
                                        size="sm"
                                        disabled={!canConfigure || busyRow || physicalPending.has(key)}
                                        onClick={() =>
                                          void runPhysicalAction(device, async () => {
                                            const result = await androidControlMode({
                                              environmentId,
                                              input: { serial: device.id, allowControl: !meta.allowControl, hostId: device.hostId },
                                            });
                                            if (result._tag === "Failure") setStopError(formatEnvironmentQueryError(result.cause));
                                          })
                                        }
                                      >
                                        {t(meta.allowControl ? "deviceUi.controlOn" : "deviceUi.controlOff")}
                                      </Button>
                                    ) : null}
                                    {device.physical && device.platform === "ios" ? (
                                      meta.paused === null ? (
                                        <span className="inline-flex items-center rounded-full border px-2 py-0.5 text-xs text-muted-foreground">
                                          {t("deviceUi.unknownControl")}
                                        </span>
                                      ) : (
                                        <Tooltip>
                                          <TooltipTrigger
                                            render={
                                              <Button
                                                variant="outline"
                                                size="sm"
                                                disabled={!canConfigure || busyRow || physicalPending.has(key)}
                                                onClick={() =>
                                                  void runPhysicalAction(device, async () => {
                                                    const result = await (meta.paused ? resume : pause)({
                                                      environmentId,
                                                      input: { udid: device.id },
                                                    });
                                                    if (result._tag === "Failure") setStopError(formatEnvironmentQueryError(result.cause));
                                                  })
                                                }
                                              />
                                            }
                                          >
                                            {t(meta.paused ? "deviceUi.resume" : "deviceUi.pause")}
                                          </TooltipTrigger>
                                          <TooltipPopup>
                                            {t("deviceUi.pauseHint")}
                                          </TooltipPopup>
                                        </Tooltip>
                                      )
                                    ) : null}
                                    {!device.physical && device.platform === "ios" ? (
                                      <Tooltip>
                                        <TooltipTrigger
                                          render={
                                            <Button
                                              variant="outline"
                                              size="icon-sm"
                                              disabled={busyRow}
                                              aria-label={`Erase ${device.name}`}
                                              onClick={() => setConfirmEraseKey(key)}
                                            />
                                          }
                                        >
                                          {isErasing(device) ? <Spinner size="xs" /> : <Trash />}
                                        </TooltipTrigger>
                                        <TooltipPopup>Erase simulator</TooltipPopup>
                                      </Tooltip>
                                    ) : null}
                                    {device.booted && !device.physical ? (
                                      <Tooltip>
                                        <TooltipTrigger
                                          render={
                                            <Button
                                              variant="outline"
                                              size="icon-sm"
                                              disabled={busyRow}
                                              aria-label={`Stop ${device.name}`}
                                              onClick={() => void stopDevices([device])}
                                            />
                                          }
                                        >
                                          {isStopping(device) ? <Spinner size="xs" /> : <Square />}
                                        </TooltipTrigger>
                                        <TooltipPopup>Stop</TooltipPopup>
                                      </Tooltip>
                                    ) : null}
                                    <Button
                                      variant="outline"
                                      size="sm"
                                      disabled={
                                        pendingDeviceKey !== null ||
                                        isStopping(device) ||
                                        isErasing(device)
                                      }
                                      aria-label={`${t(device.booted ? "deviceUi.open" : "deviceUi.start")} ${device.name}`}
                                      onClick={() => void selectDevice(key)}
                                    >
                                      {pendingDeviceKey === key ? (
                                        <Spinner size="xs" />
                                      ) : device.booted ? (
                                        <ArrowUpRight />
                                      ) : (
                                        <Play />
                                      )}
                                      {t(device.booted ? "deviceUi.open" : "deviceUi.start")}
                                    </Button>
                                  </>
                                )}
                              </div>
                            );
                          })}
                        </DiscoveryList>
                      </section>
                    ))}
                  </div>
                ) : null}
                {loaded && !hostBusy ? (
                  <div
                    className={cn(
                      "flex flex-wrap gap-2",
                      grouped.length > 0 ? "self-start" : "self-center",
                    )}
                  >
                    <Button
                      variant="outline"
                      size="sm"
                      onClick={() => void list({ environmentId, input: {} })}
                    >
                      {t("deviceUi.refreshDevices")}
                    </Button>
                    {state.hostStatus !== "failed" && stoppable.length > 0 ? (
                      <Button
                        variant="outline"
                        size="sm"
                        disabled={stoppable.every(isStopping)}
                        onClick={() =>
                          void stopDevices(stoppable.filter((device) => !isStopping(device)))
                        }
                      >
                        {t("deviceUi.stopAll")}
                      </Button>
                    ) : null}
                  </div>
                ) : null}
              </div>
            </div>
          )}
        </div>
      </div>
    </PreviewPanelShell>
  );
}

/** Holds one wait-for-authorization request's dismissal; its parent keys it by the request so a new request starts undismissed. */
function DismissibleAuthPrompt(props: { readonly reopenLabel: string; readonly children: (dismiss: () => void) => ReactNode }) {
  const [dismissed, setDismissed] = useState(false);
  if (dismissed) {
    return (
      <div className="border-b px-3 py-2">
        <Button variant="outline" size="sm" onClick={() => setDismissed(false)}>
          {props.reopenLabel}
        </Button>
      </div>
    );
  }
  return props.children(() => setDismissed(true));
}

function DeviceNotice(props: {
  readonly tone: "warning" | "error";
  readonly onDismiss: () => void;
  readonly children: ReactNode;
}) {
  return (
    <div
      role="alert"
      className={cn(
        "flex items-start gap-2 border-b px-3 py-2 text-xs",
        props.tone === "warning"
          ? "bg-warning-surface text-warning-foreground"
          : "bg-destructive/5 text-destructive",
      )}
    >
      <CircleAlert className="mt-1 size-3.5 shrink-0" />
      <div
        className="max-h-32 min-w-0 flex-1 overflow-y-auto whitespace-pre-wrap break-words"
        tabIndex={0}
      >
        {props.children}
      </div>
      <Button
        size="icon-xs"
        variant="ghost"
        aria-label={props.tone === "warning" ? "Dismiss device warning" : "Dismiss device error"}
        onClick={props.onDismiss}
      >
        <X />
      </Button>
    </div>
  );
}

function DeviceDiscoveryWarning(props: {
  readonly label: string;
  readonly detail: string;
  readonly incomplete: ReadonlyArray<DevicePlatform>;
}) {
  const [dismissed, setDismissed] = useState(false);
  if (dismissed) return null;
  return (
    <DeviceNotice tone="warning" onDismiss={() => setDismissed(true)}>
      <p className="font-medium">{props.label}</p>
      <p>{props.detail}</p>
      {props.incomplete.length > 0 ? (
        <p>{props.incomplete.map((platform) => platform === "ios" ? "iOS" : "Android").join(", ")}</p>
      ) : null}
    </DeviceNotice>
  );
}

function groupDevices(state: DeviceServiceState) {
  const groups: Array<{ platform: DevicePlatform; devices: DeviceSummary[] }> = [];
  for (const platform of ["ios", "android"] as const) {
    const devices = state.devices
      .filter((device) => device.platform === platform)
      .toSorted((a, b) => Number(b.booted) - Number(a.booted) || a.name.localeCompare(b.name));
    if (devices.length > 0) groups.push({ platform, devices });
  }
  return groups;
}
