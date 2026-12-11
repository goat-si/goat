// Seam (lane F, wp7 / message markdown; local parity sweep): replaces v1 apps/web/src/state/use-atom-query-runner.ts @916b5cc.
// Executes any async Atom query family against the active RegistryContext (appAtomRegistry inside AppAtomRegistryProvider)
// via executeAtomQuery, matching GOAT 1's label, reporting, refresh, and AbortSignal cancellation semantics.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { RegistryContext } from "@effect/atom-react";
import {
  executeAtomQuery,
  type AtomCommandResult,
  type AtomQueryOptions,
} from "~/runtime-overrides/client-runtime/state/runtime.ts";
import type { AsyncResult, Atom } from "effect/reactivity";
import { useContext } from "react";

export function useAtomQueryRunner<T, A, E>(
  family: (target: T) => Atom.Atom<AsyncResult.AsyncResult<A, E>>,
  options?: string | AtomQueryOptions,
): (target: T) => Promise<AtomCommandResult<A, E>> {
  const registry = useContext(RegistryContext);
  const explicitLabel = typeof options === "string" ? options : options?.label;
  const reportFailure = typeof options === "string" ? true : (options?.reportFailure ?? true);
  const reportDefect = typeof options === "string" ? true : (options?.reportDefect ?? true);
  const refresh = typeof options === "string" ? false : (options?.refresh ?? false);
  const signal = typeof options === "string" ? undefined : options?.signal;

  return (target: T) => {
    const atom = family(target);
    return executeAtomQuery(registry, atom, {
      label: explicitLabel ?? atom.label?.[0] ?? "atom query",
      reportFailure,
      reportDefect,
      refresh,
      ...(signal !== undefined ? { signal } : {}),
    });
  };
}
