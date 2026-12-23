// Whether a thread's device session still has its device. Apart from DevicePreviewCard.tsx, so the thread header's toggle
// does not pull the preview cards into the entry chunk.
import { LOCAL_DEVICE_HOST_ID, type DeviceServiceState } from "@goat2/contracts";

/** The session's host listed every device of its platform, so a device it does not name is gone. */
function deviceListIsComplete(state: DeviceServiceState, session: DeviceServiceState["sessions"][number]): boolean {
  const host = state.hostStatuses[session.hostId];
  const status = host?.status ?? (session.hostId === LOCAL_DEVICE_HOST_ID ? state.hostStatus : undefined);
  return (
    status === "ready" &&
    host?.incompletePlatforms?.includes(session.platform) !== true &&
    !(session.platform === "android" && host?.androidDiscoveryIncomplete === true)
  );
}

/** The session outlived its device: the host does not list it any more, and its list is complete. */
export function isSessionDeviceGone(state: DeviceServiceState, session: DeviceServiceState["sessions"][number]): boolean {
  return !state.devices.some((device) => device.hostId === session.hostId && device.id === session.deviceId) && deviceListIsComplete(state, session);
}
