import { AtomRegistry } from "effect/reactivity";

import {
  disposeOnFoundationReplace,
  type FoundationHotModule,
} from "../lib/foundation-fast-refresh";
import { makeFrameAwareRegistries } from "./frame-aware-registry";

declare const module: { readonly hot?: FoundationHotModule } | undefined;

const registries = makeFrameAwareRegistries(AtomRegistry.make());

export const appAtomRegistry = registries.registry;
/** The same atoms for the React tree (AppProviders): streamed changes reach components once per frame. */
export const appReactAtomRegistry = registries.reactRegistry;

disposeOnFoundationReplace(typeof module === "undefined" ? undefined : module.hot, () =>
  appAtomRegistry.dispose(),
);
