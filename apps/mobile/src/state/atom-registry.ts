import { AtomRegistry } from "effect/reactivity";

import {
  disposeOnFoundationReplace,
  type FoundationHotModule,
} from "../lib/foundation-fast-refresh";
import { makeFrameAwareRegistries } from "./frame-aware-registry";

declare const module: { readonly hot?: FoundationHotModule } | undefined;

/** Subscribers hear every change at once; streamed render leaves batch per frame through useFrameAtomValue. */
export const appAtomRegistry = makeFrameAwareRegistries(AtomRegistry.make()).registry;

disposeOnFoundationReplace(typeof module === "undefined" ? undefined : module.hot, () =>
  appAtomRegistry.dispose(),
);
