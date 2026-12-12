// Deferred surfaces (P4-C entry split): a v1 surface the first frame does not need (Settings screens, Fleet, Inbox, the
// thread right panel) is its own chunk. Its component renders nothing until the chunk is there, then the surface; a
// caller needs no Suspense boundary. preload() fetches the chunk ahead of use (preloadDeferredSurfaces after the first
// frame); a component mounted after the chunk arrived renders the surface in its first render.
//
// A failed fetch (offline after the first frame, a deploy that replaced the chunk) is not cached: the next preload or
// retry fetches again. Without a `failed` component the error is thrown in render, to the screen's error boundary, as a
// lazy route's would be (Fleet, Inbox and Settings mount only on their own screen); such a surface names its
// `reloadGuard`, the boundary reloads the page once and records the surface as that reload's owner, and only the surface
// rendering its component clears it (never its pending view, never content beside it), so a chunk that keeps failing
// reloads once and then shows the route's error (P14-5 Gap 1). A surface that mounts inside another screen (the right
// panel, mounted by every thread view even when closed) passes `failed`, which renders in its place with a retry, so a
// missing chunk never takes the screen around it down.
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
      /** Rendered in place of the surface while its chunk failed to load; `retry` fetches it again. */
      readonly failed: ComponentType<P & { readonly retry: () => void }>;
      readonly reloadGuard?: never;
    }
  | {
      readonly failed?: never;
      /**
       * Names this surface as the owner of the page reload its failed chunk causes (the route boundary reloads once).
       * Unique across the app (deferredSurface.test.tsx checks every literal).
       */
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
  // Mounted surfaces still waiting for the chunk, or showing `failed`: a later successful preload (a retry, an open, a
  // prefetch on intent) shows the surface in all of them.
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

/** Preload every surface in the background once the page is idle (after the first frame). */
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
