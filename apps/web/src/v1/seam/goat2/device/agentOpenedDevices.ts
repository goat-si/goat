// Ported from v1 apps/web/src/components/preview/agentOpenedDevices.ts @ 916b5ccc1b2 (session key :15-17, baselines
// :19-21, applyDeviceSnapshot :37-75, watchEnvironmentDevices :88-101) and the device branch of v1
// components/preview/floatPreview.ts:40-52. GOAT 2 has no preview mini player (seam/previewMiniPlayerStore.ts), so
// there are no floating streams to close: an agent's new device session opens its thread's right-panel device tab.
// Sessions the person opened from the Device panel stay with the panel (consumeUserOpenedDeviceSession); one seen
// while the person's request is still open stays out of the baseline, so it is judged again once the request ends.
import { scopedThreadKey, scopeThreadRef } from "@goat/client-runtime/environment";
import type { DeviceServiceState, EnvironmentId } from "@goat/contracts";

import { RIGHT_PANEL_INLINE_LAYOUT_MEDIA_QUERY } from "../../../rightPanelLayout";
import { useRightPanelStore } from "../../../rightPanelStore";
import {
  consumeUserOpenedDeviceSession,
  deviceSessionKey,
  subscribeDeviceState,
} from "../../state/device";

// Baselines survive reconnects so sessions opened during a disconnect still appear.
// The first snapshot preserves dismissed tabs; missing device summaries stay eligible.
const deviceSessionBaselines = new Map<EnvironmentId, ReadonlySet<string>>();

/** New agent device sessions open their thread's device tab once (unless the person closed that tab). */
export function applyDeviceSnapshot(
  environmentId: EnvironmentId,
  state: DeviceServiceState,
  options: { readonly sheetLayout: boolean },
): void {
  const deviceFor = (session: DeviceServiceState["sessions"][number]) =>
    state.devices.find((entry) => entry.hostId === session.hostId && entry.id === session.deviceId);

  const previous = deviceSessionBaselines.get(environmentId);
  const baseline = new Set(
    state.sessions.filter((session) => deviceFor(session) !== undefined).map(deviceSessionKey),
  );
  deviceSessionBaselines.set(environmentId, baseline);
  if (!previous || options.sheetLayout) return;
  for (const session of state.sessions) {
    const key = deviceSessionKey(session);
    if (previous.has(key)) continue;
    const device = deviceFor(session);
    if (!device) continue;
    const byPerson = consumeUserOpenedDeviceSession(session);
    if (byPerson === "opening") baseline.delete(key);
    if (byPerson !== null) continue;
    const threadRef = scopeThreadRef(environmentId, session.threadId);
    const target = {
      hostId: session.hostId,
      deviceId: session.deviceId,
      platform: device.platform,
      name: device.name,
    };
    const store = useRightPanelStore.getState();
    const shown = store.byThreadKey[scopedThreadKey(threadRef)]?.surfaces.some(
      (surface) =>
        surface.kind === "device" &&
        surface.target?.hostId === target.hostId &&
        surface.target.deviceId === target.deviceId,
    );
    if (!shown) store.openDevice(threadRef, target, true);
  }
}

export function resetDeviceSessionBaselinesForTests(): void {
  deviceSessionBaselines.clear();
}

/** Follows the environment's device sessions for the app's lifetime (v1 agentOpenedPreviews.ts:108-127). */
export function watchEnvironmentDevices(environmentId: EnvironmentId): () => void {
  return subscribeDeviceState(environmentId, (state) =>
    applyDeviceSnapshot(environmentId, state, {
      sheetLayout:
        typeof window.matchMedia === "function" &&
        window.matchMedia(RIGHT_PANEL_INLINE_LAYOUT_MEDIA_QUERY).matches,
    }),
  );
}
