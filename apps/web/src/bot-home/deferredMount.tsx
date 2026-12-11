// Paint the cheap part of a view on the click's own frame and render its heavy part right after, in a background render
// React can interrupt (React 19 `useDeferredValue` with an initial value). A bot switch commits through a synchronous
// external store, which can never be a transition, so the deferral has to live in the components it mounts: each one
// renders its placeholder on its first commit and the real subtree in the deferred render that follows.
import { useDeferredValue, type ReactNode } from "react";

/** False on the first commit of the component that calls it, true from the deferred render that follows. */
export function useDeferredMount(): boolean {
  return useDeferredValue(true, false);
}

/** Renders `fallback` on its first commit and `children` from the deferred render on. Key it by what it shows. */
export function DeferredMount({ fallback, children }: { readonly fallback: ReactNode; readonly children: ReactNode }) {
  return useDeferredMount() ? children : fallback;
}

/** Calls `run` with the first element matching `selector` once it exists, for up to `maxFrames` animation frames
 * (a deferred panel appears a frame or two after the click that opened it). */
export function whenElementMounted<T extends Element>(selector: string, run: (element: T) => void, maxFrames = 30): void {
  let frames = 0;
  const step = () => {
    const element = document.querySelector<T>(selector);
    if (element) run(element);
    else if (++frames < maxFrames) requestAnimationFrame(step);
  };
  requestAnimationFrame(step);
}

