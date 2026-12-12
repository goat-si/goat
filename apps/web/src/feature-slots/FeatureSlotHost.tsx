// The lazy half of the slot host (FeatureSlot.tsx): the generated feature index, slot selection (@goat2/features), the
// capability gate and each feature's own deferred chunk. A feature that requires nothing renders without waiting for
// the host; one that requires host capabilities or a contracts version waits for the first host_status, then renders or
// shows the host-too-old notice, and only then loads its chunk.
import { createElement, type ComponentType, type ReactNode } from "react";
import { gateFeature, selectForSlot, type FeatureSurface } from "@goat2/features";
import { deferredSurface } from "../deferredSurface.ts";
import { isElectron } from "../electronEnv.ts";
import type { HostedSlotId, WebFeatureManifest, WebSlotProps } from "../feature-sdk/slots.ts";
import type { FeatureSlotProps } from "./FeatureSlot.tsx";
import { FEATURE_MANIFESTS } from "./featureIndex.gen.ts";
import { HostTooOldNotice } from "./HostTooOldNotice.tsx";
import { useHostHello } from "./hostHello.ts";
import { SlotPending, slotLoadFailed } from "./slotFallbacks.tsx";

const SURFACE: FeatureSurface = isElectron ? "desktop" : "web";
const NO_CONTEXT = {};

export function FeatureSlotHost(props: FeatureSlotProps): ReactNode {
  const entries = selectForSlot(FEATURE_MANIFESTS, props.slot, SURFACE, props.context ?? NO_CONTEXT);
  // Nothing registered here: keep the slot's frame (a stage keeps its top bar and rail) around nothing.
  if (entries.length === 0) return props.frame ? props.frame(null) : null;
  return entries.map((entry) => (
    <FeatureEntry key={entry.manifest.id + " " + (entry.registration.when ?? "")} manifest={entry.manifest} slot={props} />
  ));
}

function FeatureEntry({ manifest, slot }: { readonly manifest: WebFeatureManifest; readonly slot: FeatureSlotProps }): ReactNode {
  const { hostCapabilities, contractsMin } = manifest.requires;
  const hello = useHostHello(hostCapabilities.length > 0 || contractsMin > 0);
  const gate = gateFeature(manifest.requires, hello);
  if (gate.status === "unknown") return slot.pending ?? null;
  if (gate.status === "host-too-old") {
    const notice = <HostTooOldNotice featureId={manifest.id} missingCapabilities={gate.missingCapabilities} />;
    return slot.frame ? slot.frame(notice) : notice;
  }
  return createElement(featureSurface(manifest, slot.slot), slot);
}

const surfaces = new Map<string, ComponentType<FeatureSlotProps>>();
const loadErrors = new Map<string, unknown>();

/** One deferred surface per feature and slot, made once: its chunk loads on first render, then renders at once. */
function featureSurface(manifest: WebFeatureManifest, slot: HostedSlotId): ComponentType<FeatureSlotProps> {
  const key = manifest.id + " " + slot;
  const known = surfaces.get(key);
  if (known) return known;
  const surface = deferredSurface<FeatureSlotProps>(
    () =>
      manifest
        .load()
        .then((module) => {
          const renderer = module.default.slots[slot];
          if (!renderer) throw new Error(manifest.id + " registers " + slot + " but its module has no renderer for it");
          // The slot id pairs the renderer with that slot's props (feature-sdk/slots.ts WebFeatureModule).
          return rendered(renderer as ComponentType<WebSlotProps[HostedSlotId]>);
        })
        .catch((error: unknown) => {
          loadErrors.set(key, error);
          throw error;
        }),
    { pending: SlotPending, failed: slotLoadFailed(() => loadErrors.get(key)) },
  );
  surfaces.set(key, surface);
  return surface;
}

function rendered(renderer: ComponentType<WebSlotProps[HostedSlotId]>): ComponentType<FeatureSlotProps> {
  return function FeatureRendered(props: FeatureSlotProps) {
    return (
      <>
        {createElement(renderer, props.props)}
        {props.loaded}
      </>
    );
  };
}
