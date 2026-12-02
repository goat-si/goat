// Seam (bundle split): lazily loads CustomSnoozeDialog (and its @daypicker/react + date-fns calendar
// bundle, ~230 KB) only when the user opens "Custom…" snooze, keeping it out of the cold boot entry chunk.
import { lazy, Suspense, useSyncExternalStore } from "react";

type SnoozeChoice = { readonly snoozedUntil: string };

let activated = false;
const listeners = new Set<() => void>();

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function getSnapshot(): boolean {
  return activated;
}

const LazyCustomSnoozeDialogHost = lazy(() =>
  import("../../../components/CustomSnoozeDialog.tsx").then((m) => ({
    default: m.CustomSnoozeDialogHost,
  })),
);

export async function requestCustomSnooze(): Promise<SnoozeChoice | null> {
  if (!activated) {
    activated = true;
    for (const listener of listeners) listener();
  }
  const mod = await import("../../../components/CustomSnoozeDialog.tsx");
  return mod.requestCustomSnooze();
}

export function CustomSnoozeDialogHost() {
  const mounted = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  if (!mounted) return null;
  return (
    <Suspense fallback={null}>
      <LazyCustomSnoozeDialogHost />
    </Suspense>
  );
}
