import { useAtomRefresh, useAtomValue } from "@effect/atom-react";
import * as Cause from "effect/Cause";
import * as Option from "effect/Option";
import { AsyncResult, Atom } from "effect/reactivity";
import { webT } from "../i18n/index.ts";

const EMPTY_ASYNC_RESULT_ATOM = Atom.make(AsyncResult.initial<never, never>(false)).pipe(
  Atom.withLabel("web-environment-query:empty"),
);

export interface EnvironmentQueryView<A, E = unknown> {
  readonly data: A | null;
  readonly dataUpdatedAt: number;
  readonly error: string | null;
  readonly failure: E | null;
  readonly isPending: boolean;
  readonly isSuccess: boolean;
  /** The settled success, as mobile's view has it: a new object only when a read succeeds. */
  readonly successResult: AsyncResult.Success<A, E> | null;
  readonly refresh: () => void;
}

export function formatEnvironmentQueryError(cause: Cause.Cause<unknown>): string {
  const error = Cause.squash(cause);
  return error instanceof Error && error.message.trim().length > 0
    ? error.message
    : webT("appError.environmentRequestFailed");
}

// AsyncResult.value falls back to previousSuccess even after the server revoked access.
const revoked = new WeakSet<object>();
function denied(result: AsyncResult.AsyncResult<unknown, unknown>): boolean {
  if (result._tag !== "Failure") return result._tag === "Success" && revoked.has(result);
  const prior = Option.getOrNull(result.previousSuccess);
  if (prior && revoked.has(prior)) return true;
  const refused = result.cause.reasons.some((reason) => {
    const error = Cause.isFailReason(reason) ? reason.error : Cause.isDieReason(reason) ? reason.defect : null;
    return typeof error === "object" && error !== null && "_tag" in error && error._tag === "EnvironmentAuthorizationError";
  });
  if (refused && prior) revoked.add(prior);
  return refused;
}

function queryUpdatedAt(result: AsyncResult.AsyncResult<unknown, unknown>, refused = denied(result)): number {
  if (refused) return 0;
  return result._tag === "Success"
    ? result.timestamp
    : result._tag === "Failure"
      ? (Option.getOrNull(result.previousSuccess)?.timestamp ?? 0)
      : 0;
}

export function useEnvironmentQuery<A, E>(
  atom: Atom.Atom<AsyncResult.AsyncResult<A, E>> | null,
): EnvironmentQueryView<A, E> {
  const selectedAtom = atom ?? EMPTY_ASYNC_RESULT_ATOM;
  const result = useAtomValue(selectedAtom);
  const refresh = useAtomRefresh(selectedAtom);
  const refused = denied(result);
  return {
    data: refused ? null : Option.getOrNull(AsyncResult.value(result)),
    dataUpdatedAt: queryUpdatedAt(result, refused),
    error: result._tag === "Failure" ? formatEnvironmentQueryError(result.cause) : null,
    failure:
      result._tag === "Failure" ? Option.getOrNull(Cause.findErrorOption(result.cause)) : null,
    isPending: atom !== null && result.waiting,
    isSuccess: result._tag === "Success" && !refused,
    successResult: result._tag === "Success" && !result.waiting && !refused ? result : null,
    refresh,
  };
}


