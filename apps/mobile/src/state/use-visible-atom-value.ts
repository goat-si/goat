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
import { usePaneGate } from "../lib/paneVisibility";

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
  const pane = usePaneGate();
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
  const subscribeWhileActive = useCallback(
    (onChange: () => void) => (active ? registry.subscribe(atom, onChange) : () => undefined),
    [registry, atom, active],
  );
  // A hidden workspace pane drops the subscription too, the same as `visible === false`, without a re-render.
  const subscribe = pane.gate(subscribeWhileActive);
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
 * (backgrounded or in Frame 0 of warm resume before `afterPaint`) AND its workspace pane is shown.
 *
 * - Keeps lazy derived atoms unsubscribed while hidden/backgrounded so they perform zero
 *   recomputations on streaming/reconnect bursts.
 * - A hidden pane (a retained tab that is not selected) unsubscribes without a re-render and,
 *   when shown again, re-reads the atom once and renders only if its value changed.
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

function useAtomValueHeldWithRegistry<A>(
  atom: Atom.Atom<A>,
  registryContext: Context<AtomRegistry.AtomRegistry>,
): A {
  const registry = useContext(registryContext);
  const pane = usePaneGate();
  const subscribe = useCallback(
    (onChange: () => void) => registry.subscribe(atom, onChange),
    [registry, atom],
  );
  const read = useCallback(() => registry.get(atom), [registry, atom]);
  return useSyncExternalStore(pane.gate(subscribe, "hold"), read, read);
}

/**
 * useAtomValue that stays subscribed (the atom keeps its state and running work) but renders
 * nothing while its workspace pane is hidden; when the pane shows again it renders once if the
 * atom changed meanwhile. For atoms that must not be torn down while a retained tab is hidden.
 * Outside a pane it behaves as useAtomValue.
 */
export const useAtomValueHeldWhileHidden: <A>(atom: Atom.Atom<A>) => A =
  REGISTRY_CONTEXT === undefined
    ? useAtomValueFallback
    : function useAtomValueHeld<A>(atom: Atom.Atom<A>): A {
        return useAtomValueHeldWithRegistry(atom, REGISTRY_CONTEXT);
      };
