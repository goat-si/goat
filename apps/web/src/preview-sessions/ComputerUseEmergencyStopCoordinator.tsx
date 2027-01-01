import { deferredSurface } from "../deferredSurface.ts";

// Deferred out of the entry and first-frame closures: always renders null and arms its hotkey
// listener right after first paint once the lazy chunk resolves.
const DeferredEmergencyStop = deferredSurface<Record<string, never>>(
  () => import("./ComputerUseEmergencyStopCoordinatorImpl.tsx").then((m) => m.ComputerUseEmergencyStopCoordinatorImpl),
  { failed: () => null },
);

export const ComputerUseEmergencyStopCoordinator = Object.assign(
  function ComputerUseEmergencyStopCoordinator() {
    return <DeferredEmergencyStop />;
  },
  { preload: () => DeferredEmergencyStop.preload() },
);
