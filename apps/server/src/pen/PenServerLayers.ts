import * as Layer from "effect/Layer";

import * as PenEnablement from "./PenEnablement.ts";
import { layerPenPhoneRoutes, layerPenRouteGate, layerPenSessionRoute } from "./PenHttp.ts";
import * as PenMembership from "./PenMembershipLayers.ts";
import * as PenMembershipWatch from "./PenMembershipWatch.ts";
import * as PenPhoneRuntime from "./PenPhoneRuntime.ts";
import * as PenRegistrar from "./PenRegistrar.ts";
import * as PenRuntime from "./PenRuntime.ts";
import * as PenSessions from "./PenSessions.ts";

/**
 * The Pen target as the server runs it: the route gate, the member session route and the runtime,
 * sharing one PenSessions, behind the build's closed PenEnablement.
 */
export const layer = Layer.mergeAll(layerPenRouteGate, layerPenSessionRoute, PenRuntime.layer).pipe(
  Layer.provide(PenRegistrar.layer),
  Layer.provideMerge(PenSessions.layer),
  Layer.provideMerge(PenEnablement.layer),
);

export { layerMainHttpServer, MainHttpServer } from "./PenRuntime.ts";

/** Shared singleton layer for Pen v1.3 phone client runtime, memoized with PenMembershipWatch. */
export const layerPhoneRuntime = PenPhoneRuntime.layer.pipe(
  Layer.provide(PenMembershipWatch.layer),
  Layer.provide(PenRegistrar.layer),
);

/** What Pen adds to a server: the target above, the membership followers, and the phone runtime. */
export const layerWithMembership = Layer.mergeAll(
  layer,
  PenMembership.layer,
  layerPenPhoneRoutes.pipe(Layer.provide(layerPhoneRuntime)),
);
