// Latest-value refs that React Compiler can compile (owner 2026-12-08: a render-time `ref.current = value` made the
// compiler skip useDirectoryEntries, its `load` took a new identity every render and FileBrowserPanel's effect looped).
// The ref is written in an insertion effect, which React runs after the render commits and before any layout effect,
// passive effect or event handler reads it, so readers outside render always see the committed value.
import { useInsertionEffect, useRef, useState, type RefObject } from "react";

/** A ref holding the value from the last committed render. Read it in effects, handlers and timers, never in render. */
export function useLatestRef<T>(value: T): RefObject<T> {
  const ref = useRef(value);
  // ratchet-allow react-effect-hooks -- publishes the committed value to handlers and effects without a render-time ref write
  useInsertionEffect(() => {
    ref.current = value;
  });
  return ref;
}

/** A function with one identity for the component's lifetime that always calls the last committed `fn`. */
export function useStableCallback<A extends unknown[], R>(fn: (...args: A) => R): (...args: A) => R {
  const latest = useLatestRef(fn);
  const [stable] = useState(() => (...args: A): R => latest.current(...args));
  return stable;
}
