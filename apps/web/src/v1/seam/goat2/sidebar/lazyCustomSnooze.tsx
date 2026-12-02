// Seam (bundle split): lazily loads CustomSnoozeDialog (and its @daypicker/react + date-fns calendar
// bundle, ~230 KB) only when the user opens "Custom…" snooze, keeping it out of the cold boot entry chunk.
import { lazy, Suspense, useEffect, useSyncExternalStore } from "react";

type SnoozeChoice = { readonly snoozedUntil: string };
type CustomSnoozeModule = typeof import("../../../components/CustomSnoozeDialog.tsx");
type PendingRequest = { readonly resolve: (choice: SnoozeChoice | null) => void };

let activated = false;
let modulePromise: Promise<CustomSnoozeModule> | null = null;
let readyModule: CustomSnoozeModule | null = null;
let mountedInnerHosts = 0;
let pendingRequest: PendingRequest | null = null;
const listeners = new Set<() => void>();

function cancelPendingRequest(): void {
  const current = pendingRequest;
  pendingRequest = null;
  current?.resolve(null);
}

function flushPendingRequest(): void {
  if (!readyModule || !pendingRequest) return;
  const current = pendingRequest;
  pendingRequest = null;
  void readyModule.requestCustomSnooze().then(current.resolve, () => current.resolve(null));
}

function loadCustomSnoozeModule(): Promise<CustomSnoozeModule> {
  if (!modulePromise) {
    modulePromise = import("../../../components/CustomSnoozeDialog.tsx").catch((error) => {
      modulePromise = null;
      throw error;
    });
  }
  return modulePromise;
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
    // Defer cancellation across a microtask so React <StrictMode>'s synchronous mount->cleanup->remount
    // cycle on CustomSnoozeDialogHost does not cancel a request before remount re-subscribes.
    queueMicrotask(() => {
      if (listeners.size === 0) {
        cancelPendingRequest();
      }
    });
  };
}

function getSnapshot(): boolean {
  return activated;
}

const LazyCustomSnoozeDialogHost = lazy(() =>
  loadCustomSnoozeModule().then((mod) => ({
    default: function SettledCustomSnoozeDialogHost() {
      const RealHost = mod.CustomSnoozeDialogHost;
      // ratchet-allow react-effect-hooks -- wait for React StrictMode's synchronous mount-cleanup-remount cycle on RealHost to settle before dispatching queued snooze requests
      useEffect(() => {
        let cancelled = false;
        mountedInnerHosts += 1;
        queueMicrotask(() => {
          if (cancelled) return;
          readyModule = mod;
          flushPendingRequest();
        });
        return () => {
          cancelled = true;
          mountedInnerHosts = Math.max(0, mountedInnerHosts - 1);
          if (mountedInnerHosts === 0) {
            readyModule = null;
          }
        };
      }, []);
      return <RealHost />;
    },
  })),
);

export function requestCustomSnooze(): Promise<SnoozeChoice | null> {
  if (readyModule) {
    return readyModule.requestCustomSnooze();
  }
  if (!activated) {
    activated = true;
    for (const listener of listeners) listener();
  }
  // If no lazy CustomSnoozeDialogHost is mounted (e.g. a unit test mounting v1 CustomSnoozeDialogHost
  // directly), dispatch straight to the real module once loaded.
  if (listeners.size === 0) {
    return loadCustomSnoozeModule().then((mod) => mod.requestCustomSnooze());
  }
  cancelPendingRequest();
  return new Promise<SnoozeChoice | null>((resolve) => {
    pendingRequest = { resolve };
    void loadCustomSnoozeModule().catch(() => {
      if (pendingRequest?.resolve === resolve) {
        cancelPendingRequest();
      }
    });
  });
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
