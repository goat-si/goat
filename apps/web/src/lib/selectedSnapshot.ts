import { useSyncExternalStore } from "react";

/** A snapshot store as useSyncExternalStore reads it. */
export interface SnapshotSource<S> {
  readonly subscribe: (onChange: () => void) => () => void;
  readonly getSnapshot: () => S;
  /** What server rendering and hydration read; getSnapshot when absent. */
  readonly getServerSnapshot?: () => S;
}

const noSubscribe = () => () => {};

/**
 * The part of a snapshot store a component reads, with zustand useStore's semantics: the component re-renders when the
 * selection changes (Object.is), not on every emit of the store. The selector returns a primitive, a member of the
 * snapshot, or an object or array under zustand's useShallow (which hands back the previous one while its fields are
 * equal); a selector that builds a fresh object on every call would re-render forever, and the hot-map-subscriptions
 * ratchet reports it. `subscribed: false` reads the current snapshot without listening (a disabled store).
 */
export function useSelectedSnapshot<S, T>(source: SnapshotSource<S>, selector: (snapshot: S) => T, subscribed = true): T {
  const getServerSnapshot = source.getServerSnapshot ?? source.getSnapshot;
  return useSyncExternalStore(
    subscribed ? source.subscribe : noSubscribe,
    () => selector(source.getSnapshot()),
    () => selector(getServerSnapshot()),
  );
}
