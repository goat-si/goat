// Seam for v1 apps/web/src/state/session.ts (goat 916b5ccc1b2): session grants for the one GOAT 2 environment.
import { type AuthEnvironmentScope, type EnvironmentId, type SessionGrantInput, sessionGrantsScope } from "@goat/contracts";
import * as Option from "effect/Option";
import { AsyncResult, Atom } from "effect/reactivity";

import { GOAT2_ENVIRONMENT_ID, GOAT2_OWNER_SESSION } from "../goat2/environment";

export const environmentSession = {
  sessionStateAtom: Atom.family((id: EnvironmentId) =>
    Atom.make(id === GOAT2_ENVIRONMENT_ID
      ? AsyncResult.success(GOAT2_OWNER_SESSION)
      : AsyncResult.initial<SessionGrantInput>())),
};

export function sessionHasScope(result: AsyncResult.AsyncResult<SessionGrantInput, unknown>, scope: AuthEnvironmentScope): boolean {
  const session = Option.getOrNull(AsyncResult.value(result));
  return result._tag !== "Failure" && session !== null && sessionGrantsScope(session, scope);
}

function grants(environmentId: EnvironmentId | null, scope: AuthEnvironmentScope): boolean {
  return environmentId === GOAT2_ENVIRONMENT_ID && sessionGrantsScope(GOAT2_OWNER_SESSION, scope);
}

export function useEnvironmentScope(environmentId: EnvironmentId | null, scope: AuthEnvironmentScope): boolean {
  return grants(environmentId, scope);
}

export function readEnvironmentScope(environmentId: EnvironmentId, scope: AuthEnvironmentScope): boolean {
  return grants(environmentId, scope);
}

export function useEnvironmentsWithScope(
  environments: ReadonlyArray<{ readonly environmentId: EnvironmentId }>,
  scope: AuthEnvironmentScope,
): ReadonlySet<EnvironmentId> {
  return new Set(environments.map((e) => e.environmentId).filter((id) => grants(id, scope)));
}

export function useEnvironmentSessionState(environmentId: EnvironmentId) {
  return {
    data: environmentId === GOAT2_ENVIRONMENT_ID ? GOAT2_OWNER_SESSION : null,
    hasError: false,
    isPending: false,
  };
}

/** wp7: no v1 prepared connection in GOAT 2 (the host WebSocket is GOAT 2's own). */
export function readPreparedConnection(_environmentId: EnvironmentId): { readonly target: { readonly label: string }; readonly httpBaseUrl: string } | null {
  return null;
}
