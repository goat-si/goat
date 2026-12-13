import * as AtomReact from "@effect/atom-react";
import type { Atom, AtomRegistry } from "effect/reactivity";
import {
  startTransition,
  useCallback,
  useContext,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type Context,
} from "react";

import { foregroundResumeCoordinator } from "./foreground-resume-coordinator";

function readOptionalExport<T, K extends keyof T>(mod: T, key: K): T[K] | undefined {
  try {
    return mod[key];
  } catch {
    return undefined;
  }
}

const REGISTRY_CONTEXT = readOptionalExport(AtomReact, "RegistryContext");

function useAtomValueWhileVisibleWithRegistry<A>(
  atom: Atom.Atom<A>,
  visible: boolean,
  registryContext: Context<AtomRegistry.AtomRegistry>,
): A {
  const registry = useContext(registryContext);
  const [backgroundPaused, setBackgroundPaused] = useState(() =>
    foregroundResumeCoordinator.isBackgroundRenderPaused(),
  );

  // oxlint-disable-next-line goat/react-effect-budget -- pauses external store subscriptions while backgrounded and unfreezes on afterPaint via startTransition
  useEffect(() => {
    const sync = () => {
      const nextPaused = foregroundResumeCoordinator.isBackgroundRenderPaused();
      if (nextPaused) {
        setBackgroundPaused(true);
      } else {
        startTransition(() => {
          setBackgroundPaused(false);
        });
      }
    };
    sync();
    return foregroundResumeCoordinator.subscribeBackgroundRenderPaused(sync);
  }, []);

  const active = visible && !backgroundPaused;
  const held = useRef<{ readonly atom: Atom.Atom<A>; readonly value: A } | null>(null);
  const subscribe = useCallback(
    (onChange: () => void) => (active ? registry.subscribe(atom, onChange) : () => undefined),
    [registry, atom, active],
  );
  const getSnapshot = () => {
    if (active || held.current === null || held.current.atom !== atom) {
      held.current = { atom, value: registry.get(atom) };
    }
    return held.current.value;
  };
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

function useAtomValueFallback<A>(atom: Atom.Atom<A>): A {
  return AtomReact.useAtomValue(atom);
}

/**
 * Subscribes to `atom` only while `visible` is true AND the app is not background-paused
 * (backgrounded or in Frame 0 of warm resume before `afterPaint`).
 *
 * - Keeps lazy derived atoms unsubscribed while hidden/backgrounded so they perform zero
 *   recomputations on streaming/reconnect bursts.
 * - Preserves synchronous reveal when `visible` flips `false -> true` during active foreground
 *   tab switching.
 * - Defers background-return catch-up until `afterPaint` inside `startTransition`, keeping
 *   Frame 0 of warm resume unblocked.
 */
export const useAtomValueWhileVisible: <A>(atom: Atom.Atom<A>, visible: boolean) => A =
  REGISTRY_CONTEXT === undefined
    ? useAtomValueFallback
    : function useAtomValueVisible<A>(atom: Atom.Atom<A>, visible: boolean): A {
        return useAtomValueWhileVisibleWithRegistry(atom, visible, REGISTRY_CONTEXT);
      };
