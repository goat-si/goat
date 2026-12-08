// Pen 2 remote device view for the right-panel Device tab: a thread that runs on another machine shows that
// machine's devices as its device service reports them (device_settings {kind: "state"} over Pen 2, the read
// Settings > Devices uses for another machine). Live video and control stay on that machine: no device stream crosses
// Pen 2, so this view is status only and says so.
import type { DeviceServiceState, DeviceSummary } from "@goat/contracts";
import type { MachineRef } from "@goat2/contracts-rs";
import { useEffect, useState } from "react";

import type { HostClient } from "../../../../host/client";
import { useOptionalHostClient } from "../../../../host/HostProvider";
import { useHostCapability } from "../../../../host/hostCapabilityHook";
import { webT } from "../../../../i18n/index.ts";
import { readDevicePhysicalMeta } from "../../state/device";
import { useWebT } from "./webI18n";

/** Another machine's device state has no event stream here, so it is read again while the tab is shown. */
export const REMOTE_DEVICE_TAB_POLL_MS = 5000;

type T = typeof webT;

const machineLabel = (machine: MachineRef) => machine.name.trim() || machine.nodeId;

export function remoteDeviceOutdatedMessage(machine: MachineRef): string {
  return webT("deviceUi.remoteOutdated", { machine: machineLabel(machine) });
}

function deviceKind(t: T, device: DeviceSummary): string {
  if (device.platform === "ios") return t(device.physical ? "deviceUi.remoteKindIosDevice" : "deviceUi.remoteKindIosSimulator");
  return t(device.physical ? "deviceUi.remoteKindAndroidDevice" : "deviceUi.remoteKindAndroidEmulator");
}

function sessionStatus(t: T, device: DeviceSummary | undefined, threadId: string): string {
  if (!device) return t("deviceUi.remoteStatusStarting");
  const meta = readDevicePhysicalMeta(device);
  if (meta.paused === true) return t("deviceUi.remoteStatusPaused");
  if (meta.waitAuth && (meta.waitAuth.threadId === undefined || meta.waitAuth.threadId === threadId)) {
    return t("deviceUi.remoteStatusWaiting", { reason: meta.waitAuth.reason });
  }
  return t("deviceUi.remoteStatusWorking");
}

export function RemoteDeviceView(props: { readonly machine: MachineRef; readonly threadId: string; readonly visible: boolean }) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const remoteDevices = useHostCapability(client, "remoteDevices");
  const machine = machineLabel(props.machine);
  if (!client || remoteDevices === false) {
    return (
      <div role="status" className="p-3 text-xs text-muted-foreground [html:lang(ko)_&]:break-keep">
        {t("deviceUi.remoteOutdated", { machine })}
      </div>
    );
  }
  if (remoteDevices === null) {
    return (
      <div role="status" className="p-3 text-xs text-muted-foreground">
        {t("deviceUi.remoteReading", { machine })}
      </div>
    );
  }
  return (
    <RemoteDeviceState key={props.machine.nodeId} client={client} machine={props.machine} threadId={props.threadId} visible={props.visible} />
  );
}

function RemoteDeviceState(props: {
  readonly client: HostClient;
  readonly machine: MachineRef;
  readonly threadId: string;
  readonly visible: boolean;
}) {
  const t = useWebT();
  const { client, machine: machineRef, visible } = props;
  const machine = machineLabel(machineRef);
  const [state, setState] = useState<DeviceServiceState | null>(null);
  const [error, setError] = useState<string | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- read another machine's device state while the tab is shown and every few seconds (no device event stream crosses Pen 2)
  useEffect(() => {
    if (!visible) return;
    let live = true;
    const read = async () => {
      const result = await client.command({ type: "device_settings", request: { kind: "state" }, machine: machineRef } as never);
      if (!live) return;
      if (!result.ok) {
        setError(result.error?.message ?? webT("deviceUi.remoteReadFailed", { machine: machineLabel(machineRef) }));
        return;
      }
      const value = (result.value as { deviceSettings?: unknown } | undefined)?.deviceSettings;
      if (value && typeof value === "object" && "devices" in value && "sessions" in value) {
        setState(value as DeviceServiceState);
        setError(null);
      }
    };
    void read();
    const timer = setInterval(() => {
      if (typeof document === "undefined" || document.visibilityState === "visible") void read();
    }, REMOTE_DEVICE_TAB_POLL_MS);
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, [client, machineRef, visible]);

  const deviceFor = (hostId: string, deviceId: string) =>
    state?.devices.find((device) => device.hostId === hostId && device.id === deviceId);
  const sessions = state?.sessions.filter((session) => session.threadId === props.threadId) ?? [];
  const running =
    state?.devices.filter(
      (device) =>
        device.booted && !sessions.some((session) => session.hostId === device.hostId && session.deviceId === device.id),
    ) ?? [];

  return (
    <div data-remote-device-view="" className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-3 text-xs">
      <div className="space-y-1">
        <p className="font-medium text-foreground">{t("deviceUi.remoteTitle", { machine })}</p>
        <p className="text-muted-foreground [html:lang(ko)_&]:break-keep">{t("deviceUi.remoteIntro", { machine })}</p>
      </div>
      {error ? (
        <p role="alert" className="text-destructive">
          {error}
        </p>
      ) : null}
      {state === null ? (
        error ? null : (
          <p role="status" className="text-muted-foreground">
            {t("deviceUi.remoteReading", { machine })}
          </p>
        )
      ) : state.hostStatus === "disabled" ? (
        <p role="status" className="text-muted-foreground">
          {t("deviceUi.remoteDisabled", { machine })}
        </p>
      ) : (
        <>
          {sessions.length > 0 ? (
            <ul aria-label={t("deviceUi.remoteThreadDevices")} className="divide-y divide-border/60 rounded-md border border-border/60">
              {sessions.map((session) => {
                const device = deviceFor(session.hostId, session.deviceId);
                return (
                  <li
                    key={`${session.hostId}:${session.deviceId}`}
                    data-remote-device-session=""
                    className="flex items-center justify-between gap-3 px-3 py-2"
                  >
                    <span className="min-w-0">
                      <span className="block truncate font-medium text-foreground">{device?.name ?? session.deviceId}</span>
                      <span className="block truncate text-muted-foreground">
                        {device
                          ? `${deviceKind(t, device)} · ${device.version}`
                          : t(session.platform === "ios" ? "deviceUi.remotePlatformIos" : "deviceUi.remotePlatformAndroid")}
                      </span>
                    </span>
                    <span className="shrink-0 text-muted-foreground">{sessionStatus(t, device, props.threadId)}</span>
                  </li>
                );
              })}
            </ul>
          ) : (
            <p role="status" className="text-muted-foreground">
              {t("deviceUi.remoteNoSession", { machine })}
            </p>
          )}
          {running.length > 0 ? (
            <div className="space-y-1">
              <p className="text-muted-foreground">{t("deviceUi.remoteAlsoRunning", { machine })}</p>
              <ul data-remote-device-running="" className="space-y-0.5">
                {running.map((device) => (
                  <li key={`${device.hostId}:${device.id}`} className="truncate text-foreground">
                    {device.name} <span className="text-muted-foreground">· {deviceKind(t, device)}</span>
                  </li>
                ))}
              </ul>
            </div>
          ) : null}
        </>
      )}
    </div>
  );
}

