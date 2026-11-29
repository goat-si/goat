// Seam (P3-W tab frame): replaces v1 apps/web/src/state/device.ts @916b5ccc1b2. The tab frame calls only useDeviceState
// (a device tab's tooltip: host label and OS version). GOAT 2 has no device service yet, so the state is v1's empty
// device state and the tooltip shows v1's own fallback ("Device host" · iOS/Android). The device lane replaces this seam
// with the v1 file. docs/PROVENANCE.md bridge table.
import type { DeviceServiceState, EnvironmentId } from "@goat/contracts";

// v1 state/device.ts:28-38, verbatim.
const EMPTY_DEVICE_STATE: DeviceServiceState = {
  hosts: [],
  hostStatus: "disabled",
  hostStatuses: {},
  devices: [],
  sessions: [],
  onboardingCompleted: false,
  agentAccessEnabled: false,
  hubBasePath: "/api/device-hub",
  revision: 0,
};

export function useDeviceState(_environmentId: EnvironmentId | null): {
  readonly state: DeviceServiceState;
  readonly loaded: boolean;
  readonly error: string | null;
  readonly refresh: () => void;
} {
  return { state: EMPTY_DEVICE_STATE, loaded: false, error: null, refresh: () => {} };
}
