import { AuthSettingsWriteScope } from "@goat2/contracts";
import type {
  DevicePlatform,
  DeviceServiceState,
  DeviceSummary,
  ScopedThreadRef,
} from "@goat2/contracts";
import { type Dispatch, type SetStateAction, useState } from "react";
import { useAtomMount } from "@effect/atom-react";
import { useWebT } from "~/device/webI18n";
import {
  selectThreadRightPanelState,
  useRightPanelStore,
  type RightPanelSurface,
} from "~/rightPanelStore";
import { focusPanelTerminalAfterClose } from "~/lib/terminalFocus";
import {
  deviceEnvironment,
  deviceHostProbeAtom,
  NO_DEVICE_PROBE_ATOM,
  readDevicePhysicalMeta,
  readProjectAgentAccess,
  useDeviceState,
  useThreadDeviceProjectId,
} from "~/state/device";
import { formatEnvironmentQueryError } from "~/state/query";
import { useEnvironmentScope } from "~/state/session";
import { useAtomCommand } from "~/state/use-atom-command";
import { deviceHubReadiness, incompleteListings } from "~/components/device/DeviceSetup";

export const deviceKey = (device: Pick<DeviceSummary, "hostId" | "id">) =>
  `${device.hostId}\u0000${device.id}`;

export function groupDevices(state: DeviceServiceState) {
  const groups: Array<{ platform: DevicePlatform; devices: DeviceSummary[] }> = [];
  for (const platform of ["ios", "android"] as const) {
    const devices = state.devices
      .filter((device) => device.platform === platform)
      .toSorted((a, b) => Number(b.booted) - Number(a.booted) || a.name.localeCompare(b.name));
    if (devices.length > 0) groups.push({ platform, devices });
  }
  return groups;
}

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
    setPhysicalPending((current) => {
      const next = new Set(current);
      next.delete(key);
      return next;
    });
  }
}

export function useDevicePanelController(props: {
  readonly threadRef: ScopedThreadRef;
  readonly surface: Extract<RightPanelSurface, { kind: "device" }>;
  readonly visible: boolean;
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
    props.visible && loaded && !hostDisabled ? deviceHostProbeAtom(environmentId) : NO_DEVICE_PROBE_ATOM,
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
  const grouped = groupDevices(state);
  const stoppable = state.devices.filter((device) => device.booted && !device.physical);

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
      input: { threadId, hostId: device.hostId, deviceId: device.id, platform: device.platform },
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
    const result = await configure({ environmentId, input }).finally(() => setConfiguringAgentAccess(false));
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

  /** Ends this thread's session of the shown device, then closes the panel. `shutdown` also powers a virtual one off. */
  const endActiveSession = (shutdown: boolean) => {
    if (!activeSession) return;
    const settleOperation = startOperation(null);
    void close({
      environmentId,
      input: {
        threadId,
        hostId: activeSession.hostId,
        deviceId: activeSession.deviceId,
        shutdown: shutdown && activeDevice?.physical !== true,
      },
    }).then((result) => {
      if (result._tag === "Failure") settleOperation(formatEnvironmentQueryError(result.cause));
      else closeSurface();
    });
  };

  const closeActive = (powerOff: boolean) => {
    if (powerOff) endActiveSession(true);
    else closeSurface();
  };
  const removeFromThread = () => endActiveSession(false);

  const bootingDevices = state.bootingDevices?.filter((device) => device.threadId === threadId) ?? [];
  const { ready: hostReady, busy: hostBusy } = deviceHubReadiness(state);
  const loading = !activeDevice && (pendingDevice !== null || hostBusy || !loaded);
  const loadError = loaded ? null : stateError;
  const diagnostics = state.hosts.flatMap((host) => {
    const status = state.hostStatuses[host.id];
    const detail = status?.detail ?? (host.kind === "local" ? state.hostStatusDetail : undefined);
    const incomplete = incompleteListings(status);
    return (detail || incomplete.length > 0) && (status?.status ?? state.hostStatus) === "ready"
      ? [{ hostId: host.id, label: host.label, detail: detail?.trim() ? detail : t("deviceUi.discovery"), incomplete }]
      : [];
  });

  return {
    environmentId, threadId, state, loaded, refreshState, list, close, disconnect, controlMode, pause, resume,
    resumeAndroid, androidControlMode, resumeDevice, canConfigure, configuringAgentAccess, threadProjectId,
    projectOverride, effectiveAgentAccess, activeProjectGrantIds, pendingDevice, pendingDeviceKey, operationError,
    setOperation, physicalPending, runPhysicalAction, confirmEraseKey, setConfirmEraseKey, stopError, setStopError,
    isStopping, isErasing, hostDisabled, sessions, activeSession, activeDevice, waitAuthDevice, waitAuthMeta,
    waitAuthKey, waitAuthReason, grouped, stoppable, selectDevice, stopDevices, toggleAgentAccess,
    revokeAllProjectGrants, eraseDevice, closeSurface, closeActive, removeFromThread, bootingDevices, hostReady, hostBusy, loading,
    loadError, diagnostics,
  };
}
