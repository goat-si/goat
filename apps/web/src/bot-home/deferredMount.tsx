// External store switches are synchronous, so each mounted view must
// defer its own heavy subtree to keep the first frame responsive.
import { useDeferredValue, type ReactNode } from "react";

/** False on the first commit of the component that calls it, true from the deferred render that follows. */
export function useDeferredMount(): boolean {
  return useDeferredValue(true, false);
}

/** Renders `fallback` on its first commit and `children` from the deferred render on. Key it by what it shows. */
export function DeferredMount({ fallback, children }: { readonly fallback: ReactNode; readonly children: ReactNode }) {
  return useDeferredMount() ? children : fallback;
}
