// The shell's slot host (P15-10). <FeatureSlot slot="..."> renders the features registered for that slot
// (apps/web/src/slot-features/<name>/manifest.ts, collected by scripts/generate-feature-index.ts into featureIndex.gen.ts).
// Slot selection, the capability gate and the feature index live in FeatureSlotHost.tsx, its own chunk, and every
// feature is a further chunk, so the entry bundle holds no manifest and no feature (apps/web/entryIsolation.ts).
import type { ReactNode } from "react";
import type { WhenContext } from "@goat2/features";
import { deferredSurface, type DeferredSurface } from "../deferredSurface.ts";
import type { HostedSlotId, WebSlotProps } from "../feature-sdk/slots.ts";
import { SlotPending, slotLoadFailed } from "./slotFallbacks.tsx";

export interface FeatureSlotProps<S extends HostedSlotId = HostedSlotId> {
  readonly slot: S;
  /** What the registrations' `when` conditions read, e.g. { item: "mcp-app" }. */
  readonly context?: WhenContext | undefined;
  readonly props: WebSlotProps[S];
  /** Shown while the slot's code loads (the feature index, then the feature) and while a gate waits on the host. */
  readonly pending?: ReactNode;
  /**
   * A chunk that does not load: "notice" (default) shows the retry notice in place; "throw" hands the error to the
   * route's boundary, as a lazy route's own chunk would (LazyRouteBoundary reloads the page once).
   */
  readonly failure?: "notice" | "throw" | undefined;
  /** Wraps a notice (load failed, host too old) so it sits where the feature would, e.g. inside the page frame. */
  readonly frame?: ((content: ReactNode) => ReactNode) | undefined;
  /** Rendered beside a feature once it rendered (a lazy route's LazyRouteLoaded marker). */
  readonly loaded?: ReactNode;
}

let hostLoadError: unknown = null;

const Host = deferredSurface<FeatureSlotProps>(
  () =>
    import("./FeatureSlotHost.tsx").then(
      (m) => m.FeatureSlotHost,
      (error: unknown) => {
        hostLoadError = error;
        throw error;
      },
    ),
  { pending: SlotPending, failed: slotLoadFailed(() => hostLoadError) },
);

export function FeatureSlot<S extends HostedSlotId>(props: FeatureSlotProps<S>) {
  return <Host {...props} />;
}

/** The slot host's chunk, for the idle preload after the first frame (surfaces.shell.ts preloadDeferredSurfaces). */
export const featureSlotHost: DeferredSurface = { preload: () => Host.preload() };
