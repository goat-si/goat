import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as ManagedRuntime from "effect/ManagedRuntime";

import { layerRemoteHttpClient } from "@goat2/client-runtime/rpc";

import * as Dpop from "../features/cloud/dpop";
import * as ManagedRelayLayer from "../features/cloud/managedRelayLayer";
import { resolveCloudPublicConfig } from "../features/cloud/publicConfig";
import * as Tracing from "../features/observability/tracing";
import * as Persistence from "../persistence/layer";
import { disposeOnFoundationReplace, type FoundationHotModule } from "./foundation-fast-refresh";
import { whenProtectedDataAvailable } from "./protectedData";
import { layerWebSocketConstructor } from "./webSocketConstructor";

declare const module: { readonly hot?: FoundationHotModule } | undefined;

function configuredRelayUrl(): string {
  return resolveCloudPublicConfig().relay.url ?? "http://relay.invalid";
}

// Tier 1: Keychain-backed storage only (MobileSecureStorage + MobileStorage).
// Starts immediately after iOS protected data unlocks without waiting for SQLite, DPoP, or Relay.
const layerSecureRuntime = Persistence.secureLayer.pipe(
  Layer.provide(Layer.effectDiscard(Effect.promise(whenProtectedDataAvailable))),
);

export const secureRuntime: ManagedRuntime.ManagedRuntime<
  Layer.Success<typeof layerSecureRuntime>,
  Layer.Error<typeof layerSecureRuntime>
> = ManagedRuntime.make(layerSecureRuntime);

export const secureLayer: Layer.Layer<
  Layer.Success<typeof layerSecureRuntime>,
  Layer.Error<typeof layerSecureRuntime>
> = Layer.effectContext(Effect.suspend(() => secureRuntime.contextEffect));

// Tier 2: Boot-critical preferences + database (reuses Tier 1 secureLayer).
// Never constructs DPoP, ManagedRelay, Tracing, HTTP/WebSocket clients, or heavy cache stores.
const layerBootRuntime = Persistence.bootLayer.pipe(Layer.provideMerge(secureLayer));

export const bootRuntime: ManagedRuntime.ManagedRuntime<
  Layer.Success<typeof layerBootRuntime>,
  Layer.Error<typeof layerBootRuntime>
> = ManagedRuntime.make(layerBootRuntime);

export const bootLayer: Layer.Layer<
  Layer.Success<typeof layerBootRuntime>,
  Layer.Error<typeof layerBootRuntime>
> = Layer.effectContext(Effect.suspend(() => bootRuntime.contextEffect));

// Tier 3: Full runtime (reuses the single shared bootLayer/secureLayer and lazily constructs
// heavy cache stores, HTTP/WebSocket clients, Tracing, DPoP, and ManagedRelay on first use).
type RuntimeLayerSource =
  | ReturnType<typeof ManagedRelayLayer.layer>
  | typeof layerWebSocketConstructor
  | typeof Dpop.layer
  | ReturnType<typeof layerRemoteHttpClient>
  | typeof Persistence.cacheLayer
  | typeof Tracing.layer
  | typeof bootLayer;

const layerRuntime: Layer.Layer<
  Layer.Success<RuntimeLayerSource>,
  Layer.Error<RuntimeLayerSource>
> = Layer.suspend(() => {
  const layerHttpClient = layerRemoteHttpClient(fetch);
  return Layer.merge(
    ManagedRelayLayer.layer(configuredRelayUrl()),
    layerWebSocketConstructor,
  ).pipe(
    Layer.provideMerge(Dpop.layer),
    Layer.provideMerge(layerHttpClient),
    Layer.provideMerge(Tracing.layer.pipe(Layer.provide(layerHttpClient))),
    Layer.provideMerge(Persistence.cacheLayer),
    Layer.provideMerge(bootLayer),
  );
});

const fullRuntime = ManagedRuntime.make(layerRuntime);

// Disposing the full runtime also tears down the shared boot and secure tiers in reverse order,
// even if an upper-tier finalizer fails or defects.
const chainedDisposeEffect = fullRuntime.disposeEffect.pipe(
  Effect.ensuring(bootRuntime.disposeEffect.pipe(Effect.ensuring(secureRuntime.disposeEffect))),
);
Object.defineProperties(fullRuntime, {
  disposeEffect: { value: chainedDisposeEffect, configurable: true },
  dispose: { value: () => Effect.runPromise(chainedDisposeEffect), configurable: true },
});

export const runtime: ManagedRuntime.ManagedRuntime<
  Layer.Success<RuntimeLayerSource>,
  Layer.Error<RuntimeLayerSource>
> = fullRuntime;

export const layer: Layer.Layer<
  Layer.Success<RuntimeLayerSource>,
  Layer.Error<RuntimeLayerSource>
> = Layer.effectContext(Effect.suspend(() => runtime.contextEffect));

disposeOnFoundationReplace(typeof module === "undefined" ? undefined : module.hot, () =>
  runtime.dispose(),
);
