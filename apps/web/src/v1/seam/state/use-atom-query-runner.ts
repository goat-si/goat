// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/state/use-atom-query-runner.ts @916b5cc. The only query families v1 code runs here are GOAT 2 seams that always fail (assets, filesystem, project search); the runner answers with that failure without a registry.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import * as Cause from "effect/Cause";
import { AsyncResult, type Atom } from "effect/reactivity";
import type { AtomCommandResult } from "@goat/client-runtime/state/runtime";

export function useAtomQueryRunner<T, A, E>(
  _family: (target: T) => Atom.Atom<AsyncResult.AsyncResult<A, E>>,
  _options?: string | object,
): (target: T) => Promise<AtomCommandResult<A, E>> {
  return () =>
    Promise.resolve(
      AsyncResult.failure(Cause.fail(new Error("Not available in GOAT 2 yet."))) as unknown as AtomCommandResult<A, E>,
    );
}
