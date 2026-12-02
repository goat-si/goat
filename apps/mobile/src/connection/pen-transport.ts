import {
  layerPenTransportRegistryFromService,
  makePenTransportRegistry,
  type PenTransportRegistryService,
} from "@goat/client-runtime/connection/pen-transport";
import { layerRemoteHttpClient } from "@goat/client-runtime/rpc";
import type { HttpClient } from "effect/http";
import * as Layer from "effect/Layer";
import type * as Socket from "effect/socket/Socket";

import {
  createNativePenRelaySocketFactory,
  isNativePenRelaySocketAvailable,
  type PenRelaySocketFactory,
} from "../../modules/goat-pen-socket";
import {
  layerWebSocketConstructor,
  mobileBaseWebSocketConstructor,
} from "../lib/webSocketConstructor";

let cachedRelaySocketFactory: PenRelaySocketFactory | null | undefined;
let cachedPenTransport: PenTransportRegistryService | null | undefined;

export function getMobilePenRelaySocketFactory(): PenRelaySocketFactory | null {
  if (cachedRelaySocketFactory !== undefined) {
    return cachedRelaySocketFactory;
  }
  if (!isNativePenRelaySocketAvailable()) {
    cachedRelaySocketFactory = null;
    return null;
  }
  cachedRelaySocketFactory = createNativePenRelaySocketFactory();
  return cachedRelaySocketFactory;
}

export function getMobilePenTransport(): PenTransportRegistryService | null {
  if (cachedPenTransport !== undefined) {
    return cachedPenTransport;
  }
  const relaySocketFactory = getMobilePenRelaySocketFactory();
  if (relaySocketFactory === null) {
    cachedPenTransport = null;
    return null;
  }
  cachedPenTransport = makePenTransportRegistry({
    relaySocketFactory,
    baseFetch: fetch,
    ...(mobileBaseWebSocketConstructor === undefined
      ? {}
      : { baseWebSocketConstructor: mobileBaseWebSocketConstructor }),
  });
  return cachedPenTransport;
}

/**
 * Provides `HttpClient` and `Socket.WebSocketConstructor` (plus `PenTransportRegistry`
 * in the runtime context whenever the native Pen relay socket module is available).
 */
export const layerMobilePenTransport: Layer.Layer<
  HttpClient.HttpClient | Socket.WebSocketConstructor
> = Layer.suspend(() => {
  const transport = getMobilePenTransport();
  if (transport === null) {
    return Layer.merge(layerRemoteHttpClient(fetch), layerWebSocketConstructor);
  }
  return layerPenTransportRegistryFromService(transport);
});
