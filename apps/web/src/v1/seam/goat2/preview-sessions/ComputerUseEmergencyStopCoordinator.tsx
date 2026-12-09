import { useWebT } from "../../../../i18n/index.ts";
import { toastManager } from "../../../components/ui/toast.tsx";
import {
  devicePause,
  devicePhysicalList,
  devicePhysicalPause,
  readDevicePhysicalMeta,
  useDeviceState,
} from "../../state/device.ts";
import { useEscEmergencyStop } from "../cua/ComputerUseEscStopNotice.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { useComputerUseSessions } from "./useComputerUseSessions.ts";

/** Keeps the emergency stop available independently of the current screen. */
export function ComputerUseEmergencyStopCoordinator() {
  const t = useWebT();
  const { desktopActive, browserActive, client } = useComputerUseSessions({ trackPreviewExpiry: false });
  // One host stop halts this host's desktop and built-in browser automation together.
  const screenActive = (desktopActive || browserActive === true) && client !== null;
  const { state } = useDeviceState(GOAT2_ENVIRONMENT_ID);

  const physicalIds: string[] = [];
  const unknownIosIds: string[] = [];
  const genericTargets: Array<{ readonly deviceId: string; readonly hostId: string }> = [];
  const seenPhysical = new Set<string>();
  const seenUnknown = new Set<string>();
  const seenGeneric = new Set<string>();

  for (const session of state.sessions) {
    const device = state.devices.find(
      (item) => item.hostId === session.hostId && item.id === session.deviceId,
    );
    const key = `${session.hostId}\u0000${session.deviceId}`;
    if (!device) {
      if (session.platform === "ios" && session.hostId === "local") {
        if (!seenUnknown.has(session.deviceId)) {
          seenUnknown.add(session.deviceId);
          unknownIosIds.push(session.deviceId);
        }
      } else if (!seenGeneric.has(key)) {
        seenGeneric.add(key);
        genericTargets.push({ deviceId: session.deviceId, hostId: session.hostId });
      }
      continue;
    }

    const meta = readDevicePhysicalMeta(device);
    if (meta.paused === true) continue;

    if (device.physical && device.platform === "ios" && session.hostId === "local") {
      if (meta.allowControl === false) continue;
      if (meta.allowControl === true) {
        if (!seenPhysical.has(session.deviceId)) {
          seenPhysical.add(session.deviceId);
          physicalIds.push(session.deviceId);
        }
      } else if (!seenUnknown.has(session.deviceId)) {
        seenUnknown.add(session.deviceId);
        unknownIosIds.push(session.deviceId);
      }
      continue;
    }

    // Active iOS Simulator, Android Emulator, physical Android, or remote device session.
    if (!seenGeneric.has(key)) {
      seenGeneric.add(key);
      genericTargets.push({ deviceId: session.deviceId, hostId: session.hostId });
    }
  }

  const hasDeviceCandidates =
    physicalIds.length > 0 || unknownIosIds.length > 0 || genericTargets.length > 0;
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
    active: screenActive || hasDeviceCandidates,
    capture: true,
    onEmergencyStop: (source) => {
      if (source !== "keyboard") return;
      if (screenActive && client) run(() => client.stopComputerUse("Stopped computer use"));
      for (const udid of physicalIds) run(() => devicePhysicalPause({ udid }, GOAT2_ENVIRONMENT_ID));
      for (const target of genericTargets) {
        run(() =>
          devicePause(
            { deviceId: target.deviceId, hostId: target.hostId },
            GOAT2_ENVIRONMENT_ID,
          ),
        );
      }
      if (unknownIosIds.length) run(async () => {
        const devices = await devicePhysicalList();
        const results = await Promise.all(devices
          .filter((device) => unknownIosIds.includes(device.udid) && device.allowControl === true && device.paused !== true)
          .map((device) => devicePhysicalPause({ udid: device.udid }, GOAT2_ENVIRONMENT_ID)));
        for (const result of results) {
          if (result && typeof result === "object" && "ok" in result && result.ok === false) reportFailure();
        }
      });
    },
  });
  return null;
}
