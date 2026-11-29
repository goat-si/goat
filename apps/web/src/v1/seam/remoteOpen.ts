// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/remoteOpen.ts @916b5cc. GOAT 2's host runs on this machine: opening is local (v1's local-exec state), never resolved for shell actions since GOAT 2 has none.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId } from "@goat/contracts";

export interface RemoteOpenHost {
  readonly kind: string;
  readonly host: string;
  readonly username?: string;
}

export type RemoteOpenState =
  | { readonly mode: "local-exec"; readonly desktopService?: true }
  | { readonly mode: "remote-links"; readonly host: RemoteOpenHost }
  | { readonly mode: "remote-unavailable" };

export type RemoteOpenMode = RemoteOpenState["mode"];

export interface RemoteOpenResolution {
  readonly state: RemoteOpenState;
  readonly isResolved: boolean;
}

const LOCAL_EXEC: RemoteOpenState = { mode: "local-exec" };
const UNRESOLVED: RemoteOpenResolution = { state: LOCAL_EXEC, isResolved: false };

export function resolveRemoteOpenState(_input: object): RemoteOpenState {
  return LOCAL_EXEC;
}

export function useRemoteOpenResolution(_environmentId: EnvironmentId | null): RemoteOpenResolution {
  return UNRESOLVED;
}
