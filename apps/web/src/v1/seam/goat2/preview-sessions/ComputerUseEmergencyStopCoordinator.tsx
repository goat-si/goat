import { useWebT } from "../../../../i18n/index.ts";
import { toastManager } from "../../../components/ui/toast.tsx";
import { devicePhysicalList, devicePhysicalPause, readDevicePhysicalMeta, useDeviceState } from "../../state/device.ts";
import { useEscEmergencyStop } from "../cua/ComputerUseEscStopNotice.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { useComputerUseSessions } from "./useComputerUseSessions.ts";

/** Keeps the emergency stop available independently of the current screen. */
export function ComputerUseEmergencyStopCoordinator() {
  const t = useWebT();
  const { desktopActive, client } = useComputerUseSessions({ trackPreviewExpiry: false });
  const { state } = useDeviceState(GOAT2_ENVIRONMENT_ID);
  const candidates = state.sessions.filter((session) => {
    if (session.platform !== "ios" || session.hostId !== "local") return false;
    const device = state.devices.find((item) => item.hostId === session.hostId && item.id === session.deviceId);
    if (!device) return true;
    const meta = readDevicePhysicalMeta(device);
    return device.physical && meta.allowControl !== false && meta.paused !== true;
  });
  const physicalIds = [...new Set(candidates.filter((session) => {
    const device = state.devices.find((item) => item.hostId === session.hostId && item.id === session.deviceId);
    return device && readDevicePhysicalMeta(device).allowControl === true;
  }).map((session) => session.deviceId))];
  const unknownIds = [...new Set(candidates.filter((session) => !physicalIds.includes(session.deviceId)).map((session) => session.deviceId))];
  const reportFailure = (error?: unknown) => {
    const detail = error instanceof Error ? error.message : undefined;
    toastManager.add({ type: "error", title: t("sidebar.toast.stopFailed"), ...(detail ? { description: detail } : {}) });
  };
  const run = (action: () => Promise<unknown>) => {
    void Promise.resolve().then(action).then((result) => {
      if (result && typeof result === "object" && "ok" in result && result.ok === false) reportFailure();
    }, reportFailure);
  };
  useEscEmergencyStop({
    active: (desktopActive && client !== null) || candidates.length > 0,
    capture: true,
    onEmergencyStop: (source) => {
      if (source !== "keyboard") return;
      if (desktopActive && client) run(() => client.stopComputerUse("Stopped with Esc"));
      for (const udid of physicalIds) run(() => devicePhysicalPause({ udid }, GOAT2_ENVIRONMENT_ID));
      if (unknownIds.length) run(async () => {
        const devices = await devicePhysicalList();
        const results = await Promise.all(devices
          .filter((device) => unknownIds.includes(device.udid) && device.allowControl === true && device.paused !== true)
          .map((device) => devicePhysicalPause({ udid: device.udid }, GOAT2_ENVIRONMENT_ID)));
        for (const result of results) {
          if (result && typeof result === "object" && "ok" in result && result.ok === false) reportFailure();
        }
      });
    },
  });
  return null;
}
