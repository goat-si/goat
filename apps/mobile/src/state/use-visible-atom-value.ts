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

interface PauseState {
  readonly visible: boolean;
  readonly paused: boolean;
}

function readPauseState(visible: boolean): PauseState {
  return {
    visible,
    paused: visible && foregroundResumeCoordinator.isBackgroundRenderPaused(),
  };
}

function useAtomValueWhileVisibleWithRegistry<A>(
  atom: Atom.Atom<A>,
  visible: boolean,
  registryContext: Context<AtomRegistry.AtomRegistry>,
): A {
  const registry = useContext(registryContext);
  // Store `{ visible, paused }` in React state and read the coordinator inside state updaters
  // (matching lib/clock.ts) so Metro's React Compiler never caches `paused` solely on `visible`
  // while hidden (`visible === false`) consumers hold zero coordinator subscriptions.
  const readCurrentPauseState = () => readPauseState(visible);
  const [pauseState, setPauseState] = useState<PauseState>(readCurrentPauseState);
  if (pauseState.visible !== visible) {
    setPauseState(readCurrentPauseState);
  }
  const paused = pauseState.paused;

  // oxlint-disable-next-line goat/react-effect-budget -- pauses visible external store subscriptions while backgrounded and unfreezes on afterPaint via startTransition; no-ops while hidden
  useEffect(() => {
    if (!visible) return;
    const sync = () => {
      const nextPaused = foregroundResumeCoordinator.isBackgroundRenderPaused();
      if (nextPaused) {
        setPauseState((prev) =>
          prev.visible && prev.paused ? prev : { visible: true, paused: true },
        );
      } else {
        startTransition(() => {
          setPauseState((prev) =>
            prev.visible && !prev.paused ? prev : { visible: true, paused: false },
          );
        });
      }
    };
    sync();
    return foregroundResumeCoordinator.subscribeBackgroundRenderPaused(sync);
  }, [visible]);

  const active = visible && !paused;
  const held = useRef<{
    readonly registry: AtomRegistry.AtomRegistry;
    readonly atom: Atom.Atom<A>;
    readonly value: A;
  } | null>(null);
  const subscribe = useCallback(
    (onChange: () => void) => (active ? registry.subscribe(atom, onChange) : () => undefined),
    [registry, atom, active],
  );
  const getSnapshot = () => {
    if (
      active ||
      held.current === null ||
      held.current.registry !== registry ||
      held.current.atom !== atom
    ) {
      held.current = { registry, atom, value: registry.get(atom) };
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
 * - Hidden (`visible === false`) consumers hold zero coordinator subscriptions and perform
 *   zero re-renders across backgrounding, Frame 0, and `afterPaint`.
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
