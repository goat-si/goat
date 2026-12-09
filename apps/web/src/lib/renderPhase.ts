// Render-phase work that must run on every render, inside a component or hook React Compiler compiles.
//
// The compiler caches a computation on the reactive values it reads, so a render-time read of state React does not
// track (a ref, a module cache, the clock, an external store's snapshot) would be cached on fewer inputs once the
// function compiles, and a render-time ref write would be flagged and leave the whole function uncompiled.
// useRenderPhase calls run() on every render, like the uncompiled code did: the compiler never caches a hook call and
// treats its result as a value that may change on any render, so whatever derives from it is recomputed whenever the
// result changes. Keep run() small and give it only the reads and writes that are render-time on purpose; return
// values whose identity changes when their contents do (a mutated container would leave derived caches stale).

/** Calls `run` during every render and returns its result; see the module comment for what belongs inside. */
export function useRenderPhase<T>(run: () => T): T {
  return run();
}
