import { useLatestRef } from "../../../../lib/useLatest";
import { useEffect } from "react";
import { acquirePowerSaveHold, readGoat2DesktopBridge } from "../../../../desktop/useDesktopBridges.ts";
import { deviceList, useDeviceState } from "../../state/device.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";

const POWER_KEY = "goat2:open-local-physical-devices";

/** Observe the shared device store for wake and power management. */
export function DeviceSystemCoordinator() {
  const bridge = readGoat2DesktopBridge();
  const { state, loaded } = useDeviceState(bridge ? GOAT2_ENVIRONMENT_ID : null);
  const enabled = loaded && state.hostStatus !== "disabled";
  const enabledRef = useLatestRef(enabled);
  const hasPhysicalSession = enabled && state.sessions.some((session) =>
    state.hosts.some((host) => host.id === session.hostId && host.kind === "local") &&
    state.devices.some((device) => device.hostId === session.hostId && device.id === session.deviceId && device.physical),
  );
  // oxlint-disable-next-line goat/react-effect-budget -- subscribes to the desktop bridge's system wake events (external source) for the app lifetime
  useEffect(() => {
    if (!bridge?.onSystemWake) return;
    return bridge.onSystemWake((event) => {
      if (event.reason === "suspend" || !enabledRef.current) return;
      void deviceList().catch((error: unknown) => console.error("Failed to refresh devices after system wake", error));
    });
  }, [bridge]);
  // oxlint-disable-next-line goat/react-effect-budget -- holds and releases the OS power-save block while a local physical device session is open
  useEffect(() => {
    if (!hasPhysicalSession) return;
    return acquirePowerSaveHold(POWER_KEY, "prevent-app-suspension", bridge);
  }, [bridge, hasPhysicalSession]);
  return null;
}
