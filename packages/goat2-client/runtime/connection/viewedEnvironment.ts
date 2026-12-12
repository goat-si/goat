import type { EnvironmentId } from "@goat2/contracts";

/** The machine the person is looking at (the focused one, else home); null when none is set. */
let viewed: EnvironmentId | null = null;
const listeners = new Set<(id: EnvironmentId | null) => void>();

export function setViewedEnvironment(id: EnvironmentId | null): void {
  if (id === viewed) return;
  viewed = id;
  for (const listener of [...listeners]) listener(id);
}

export function getViewedEnvironment(): EnvironmentId | null {
  return viewed;
}

/** Calls the listener on each change of the viewed environment; returns the unsubscribe. */
export function subscribeViewedEnvironment(
  listener: (id: EnvironmentId | null) => void,
): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
