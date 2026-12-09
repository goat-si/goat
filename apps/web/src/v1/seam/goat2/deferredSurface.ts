// Deferred surfaces (P4-C entry split): a v1 surface the first frame does not need (Settings screens, Fleet, Inbox, the
// thread right panel) is its own chunk. Its component renders inside its own Suspense (fallback null), so a caller needs
// no boundary of its own, and preload() fetches the chunk ahead of use (preloadDeferredSurfaces after the first frame).
// A component mounted after the chunk arrived renders it directly, without a suspended frame. Each mounted instance keeps
// the element type it started with, so the chunk arriving never remounts a subtree that already shows (its state stays).
import { createElement, lazy, Suspense, useState, type ComponentType } from "react";

export interface DeferredSurface {
  /** Fetch the chunk now; resolves once the component can render without suspending. */
  preload(): Promise<void>;
}

export function deferredSurface<P extends object>(load: () => Promise<ComponentType<P>>): ComponentType<P> & DeferredSurface {
  let loaded: ComponentType<P> | null = null;
  let pending: Promise<void> | null = null;
  const preload = (): Promise<void> => {
    pending ??= load().then(
      (component) => { loaded = component; },
      (error: unknown) => {
        // A failed fetch (offline, a new deploy) is tried again by the next preload or render, whose error boundary shows it.
        pending = null;
        throw error;
      },
    );
    return pending;
  };
  const Lazy = lazy(async () => {
    await preload();
    return { default: loaded as ComponentType<P> };
  });
  function Deferred(props: P) {
    const [Component] = useState<ComponentType<P>>(() => loaded ?? Lazy);
    return createElement(Suspense, { fallback: null }, createElement(Component, props));
  }
  return Object.assign(Deferred, { preload });
}

/** Preload every surface in the background once the page is idle (after the first frame). */
export function preloadWhenIdle(surfaces: ReadonlyArray<DeferredSurface>): void {
  const run = () => {
    for (const surface of surfaces) {
      // Rejections are retried on render (deferredSurface); the preload itself has nobody to tell.
      surface.preload().catch(() => undefined);
    }
  };
  const idle = (globalThis as { requestIdleCallback?: (cb: () => void, options?: { timeout: number }) => number }).requestIdleCallback;
  if (idle) idle(run, { timeout: 2_000 });
  else setTimeout(run, 0);
}
