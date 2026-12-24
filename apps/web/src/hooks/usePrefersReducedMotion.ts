import { useSyncExternalStore } from "react";
import { prefersReducedMotion, subscribePrefersReducedMotion } from "../lib/reducedMotion.ts";

/** prefersReducedMotion() that renders again when the system setting or the app's own switch changes. */
export function usePrefersReducedMotion(): boolean {
  return useSyncExternalStore(subscribePrefersReducedMotion, prefersReducedMotion, () => false);
}
