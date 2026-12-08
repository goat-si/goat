// UI-01: one live view per device. Two right panels can be on screen together (a thread and a bot pane in the
// workspace) and both can show the same device; each would open its own stream and fight over the device's single
// input connection. The panel shown last holds the device, the others say where it is and can take it back.
import { useSyncExternalStore } from "react";

const claims = new Map<string, readonly string[]>();
const listeners = new Set<() => void>();

const emit = () => {
  for (const listener of [...listeners]) listener();
};

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};

export const deviceLiveViewKey = (environmentId: string, hostId: string, deviceId: string) =>
  `${environmentId}\u0000${hostId}\u0000${deviceId}`;

/** Makes `viewId` the view that shows the device; the returned release hands it to the previous holder. */
export function claimDeviceLiveView(key: string, viewId: string): () => void {
  claims.set(key, [...(claims.get(key) ?? []).filter((id) => id !== viewId), viewId]);
  emit();
  return () => {
    const current = claims.get(key);
    if (!current?.includes(viewId)) return;
    const next = current.filter((id) => id !== viewId);
    if (next.length > 0) claims.set(key, next);
    else claims.delete(key);
    emit();
  };
}

/** The view that shows the device now, or null when no visible view holds it. */
export function deviceLiveViewOwner(key: string): string | null {
  const current = claims.get(key);
  return current?.[current.length - 1] ?? null;
}

export function useDeviceLiveViewOwner(key: string): string | null {
  return useSyncExternalStore(subscribe, () => deviceLiveViewOwner(key), () => null);
}

export function resetDeviceLiveViewsForTests(): void {
  claims.clear();
  emit();
}

