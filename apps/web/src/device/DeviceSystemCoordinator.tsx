import { deferredSurface } from "../deferredSurface.ts";
import { readGoat2DesktopBridge } from "../desktop/useDesktopBridges.ts";

// Deferred out of the entry and first-frame closures: inert without the desktop bridge and always
// renders null.
const DeferredDeviceSystemCoordinator = deferredSurface<Record<string, never>>(
  () => import("./DeviceSystemCoordinatorImpl.tsx").then((m) => m.DeviceSystemCoordinatorImpl),
  { failed: () => null },
);

export const DeviceSystemCoordinator = Object.assign(
  function DeviceSystemCoordinator() {
    if (!readGoat2DesktopBridge()) return null;
    return <DeferredDeviceSystemCoordinator />;
  },
  { preload: () => DeferredDeviceSystemCoordinator.preload() },
);
