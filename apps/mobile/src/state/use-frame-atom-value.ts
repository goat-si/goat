import { RegistryContext } from "@effect/atom-react";
import type { Atom } from "effect/reactivity";
import { useCallback, useContext, useSyncExternalStore } from "react";

import { frameRenderRegistry } from "./frame-aware-registry";

/**
 * useAtomValue for streamed render leaves (live reply and reasoning text, thread shells, visible turn items). On the
 * app's registry an atom's own changes re-render once per frame, so deltas from separate tasks share one commit;
 * explicit writes still render at once. Services and commands keep plain registry subscriptions, which stay synchronous.
 */
export function useFrameAtomValue<A>(atom: Atom.Atom<A>): A {
  const registry = useContext(RegistryContext);
  const renderRegistry = frameRenderRegistry(registry);
  const subscribe = useCallback(
    (onChange: () => void) => renderRegistry.subscribe(atom, onChange),
    [renderRegistry, atom],
  );
  const read = useCallback(() => registry.get(atom), [registry, atom]);
  return useSyncExternalStore(subscribe, read, read);
}
