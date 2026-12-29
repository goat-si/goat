// Preloaded surfaces render immediately without Suspense. Failed fetches stay retryable.
// Embedded panels handle errors in place so a missing chunk can't take down the surrounding screen.
// Routes delegate to the boundary for one reload. Only a successful render clears the surface's guard.
import { createElement, useEffect, useState, type ComponentType } from "react";
import { clearSurfaceReloadGuard, surfaceLoadError } from "./components/RootErrorBoundary.tsx";

export interface DeferredSurface {
  /** Fetch the chunk now; resolves once the component renders without waiting, rejects when the fetch failed. */
  preload(): Promise<void>;
}

export type DeferredSurfaceOptions<P> = {
  /** Rendered in place of the surface while its chunk loads (default: nothing), e.g. the skeleton the surface replaces. */
  readonly pending?: ComponentType<P>;
} & (
  | {
      readonly failed: ComponentType<P & { readonly retry: () => void }>;
      readonly reloadGuard?: never;
    }
  | {
      readonly failed?: never;
      /** App-wide unique reload owner, checked by deferredSurface.test.tsx. */
      readonly reloadGuard: string;
    }
);

interface DeferredView<P> {
  readonly component: ComponentType<P> | null;
  readonly error: unknown;
  readonly attempt: number;
}

export function deferredSurface<P extends object>(
  load: () => Promise<ComponentType<P>>,
  options: DeferredSurfaceOptions<P>,
): ComponentType<P> & DeferredSurface {
  let loaded: ComponentType<P> | null = null;
  let pending: Promise<void> | null = null;
  // A successful retry updates every mounted instance, including those showing an error.
  const waiting = new Set<() => void>();
  const preload = (): Promise<void> => {
    pending ??= load().then(
      (component) => {
        loaded = component;
        for (const show of waiting) show();
      },
      (error: unknown) => {
        pending = null;
        throw error;
      },
    );
    return pending;
  };
  const Failed = options.failed;
  const Pending = options.pending;
  const reloadGuard = options.reloadGuard;
  function Deferred(props: P) {
    const [view, setView] = useState<DeferredView<P>>(() => ({ component: loaded, error: null, attempt: 0 }));
    // ratchet-allow react-effect-hooks -- fetches the deferred chunk after mount and again on retry (the result is component state); once rendered, clears the reload guard the surface owns.
    useEffect(() => {
      if (view.component !== null) {
        // The surface rendered its component: only now does its reload guard clear.
        if (reloadGuard !== undefined) clearSurfaceReloadGuard(reloadGuard);
        return;
      }
      let live = true;
      const show = () => { if (live && loaded !== null) setView((v) => ({ ...v, component: loaded, error: null })); };
      waiting.add(show);
      if (loaded !== null) show();
      else if (view.error === null) {
        preload().then(show, (error: unknown) => {
          if (live) setView((v) => ({ ...v, error: reloadGuard === undefined ? error : surfaceLoadError(reloadGuard, error) }));
        });
      }
      return () => {
        live = false;
        waiting.delete(show);
      };
    }, [view.component, view.error, view.attempt]);
    if (view.component !== null) return createElement(view.component, props);
    if (view.error !== null) {
      if (!Failed) throw view.error;
      return createElement(Failed, { ...props, retry: () => setView((v) => ({ component: null, error: null, attempt: v.attempt + 1 })) });
    }
    return Pending ? createElement(Pending, props) : null;
  }
  return Object.assign(Deferred, { preload });
}

export function preloadWhenIdle(surfaces: ReadonlyArray<DeferredSurface>): void {
  const run = () => {
    for (const surface of surfaces) {
      // A failed preload is fetched again when the surface mounts, which shows the error (deferredSurface above).
      surface.preload().catch(() => undefined);
    }
  };
  const idle = (globalThis as { requestIdleCallback?: (cb: () => void, options?: { timeout: number }) => number }).requestIdleCallback;
  if (idle) idle(run, { timeout: 2_000 });
  else setTimeout(run, 0);
}
