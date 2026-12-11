// Seam for v1 apps/web/src/state/session.ts (goat 916b5ccc1b2): session grants for the one GOAT 2 environment.
import { type AuthEnvironmentScope, type EnvironmentId, type SessionGrantInput, sessionGrantsScope } from "@goat2/contracts";
import * as Option from "effect/Option";
import { AsyncResult, Atom } from "effect/reactivity";

import { useHostSelector } from "../../../host/HostProvider.tsx";
import { GOAT2_ENVIRONMENT_ID, GOAT2_OWNER_SESSION } from "../goat2/environment";
import { addProjectMachineFor } from "../goat2/palette/addProjectTarget";
import { hostHttpBase } from "../goat2/timeline/assetUrl.ts";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { timelineHostAtom } from "../goat2/timeline/hostItems";

export const environmentSession = {
  sessionStateAtom: Atom.family((id: EnvironmentId) =>
    Atom.make<AsyncResult.AsyncResult<SessionGrantInput, Error>>(id === GOAT2_ENVIRONMENT_ID
      ? AsyncResult.success(GOAT2_OWNER_SESSION)
      : AsyncResult.initial())),
};

export function sessionHasScope(result: AsyncResult.AsyncResult<SessionGrantInput, unknown>, scope: AuthEnvironmentScope): boolean {
  const session = Option.getOrNull(AsyncResult.value(result));
  return result._tag !== "Failure" && session !== null && sessionGrantsScope(session, scope);
}

function grants(environmentId: EnvironmentId | null, scope: AuthEnvironmentScope): boolean {
  // Lane RP: the person's own session also adds projects on the New chat's other machine, which checks the same
  // person-trust (ControlThreads) on its side.
  const owned = environmentId === GOAT2_ENVIRONMENT_ID || addProjectMachineFor(environmentId) !== null;
  return owned && sessionGrantsScope(GOAT2_OWNER_SESSION, scope);
}

export function useEnvironmentScope(environmentId: EnvironmentId | null, scope: AuthEnvironmentScope): boolean {
  return grants(environmentId, scope);
}

export function readEnvironmentScope(environmentId: EnvironmentId, scope: AuthEnvironmentScope): boolean {
  return grants(environmentId, scope);
}

/** G20 (lifted CommandPalette): GOAT 2's local host is never proxied through a v1 Hub. */
export function readEnvironmentProxiedByHub(_environmentId: EnvironmentId): boolean {
  return false;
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
export function readPreparedConnection(environmentId: EnvironmentId): { readonly target: { readonly label: string }; readonly httpBaseUrl: string } | null {
  const client = appAtomRegistry.get(timelineHostAtom);
  const base = client?.uploadHttpBase ?? null;
  return environmentId === GOAT2_ENVIRONMENT_ID && client?.getSnapshot().connection === "open" && base
    ? { target: { label: "GOAT 2" }, httpBaseUrl: base } : null;
}

/** P3-F (lifted FilePreviewPanel retries its media once the connection is back): GOAT 2's one host while connected,
 * with its HTTP origin (v1 usePreparedConnection, state/session.ts:91-97). */
export function usePreparedConnection(
  environmentId: EnvironmentId | null,
): Option.Option<{ readonly target: { readonly label: string }; readonly httpBaseUrl: string }> {
  const open = useHostSelector((s) => s.connection === "open", Object.is);
  if (environmentId !== GOAT2_ENVIRONMENT_ID || !open) return Option.none();
  return Option.some({ target: { label: "GOAT 2" }, httpBaseUrl: hostHttpBase() ?? window.location.origin });
}
