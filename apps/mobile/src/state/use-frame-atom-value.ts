import { RegistryContext } from "@effect/atom-react";
import type { Atom } from "effect/reactivity";
import { useContext, useSyncExternalStore } from "react";

import { frameRenderRegistry } from "./frame-aware-registry";

/**
 * useAtomValue for streamed render leaves (live reply and reasoning text, thread shells, visible turn items). On the
 * app's registry an atom's own changes re-render once per frame, so deltas from separate tasks share one commit;
 * explicit writes still render at once. Services and commands keep plain registry subscriptions, which stay synchronous.
 */
export function useFrameAtomValue<A>(atom: Atom.Atom<A>): A {
  const registry = useContext(RegistryContext);
  const renderRegistry = frameRenderRegistry(registry);
  const subscribe = (onChange: () => void) => renderRegistry.subscribe(atom, onChange);
  const read = () => registry.get(atom);
  return useSyncExternalStore(subscribe, read, read);
}
