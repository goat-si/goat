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

// Lane F (new-thread brief, details card): the lifted OpenInPicker's remote reads (v1 remoteOpen.ts:178-226). GOAT 2's host
// is this machine, so opening is local: no remote-capable editors, no remote link to open, the remote hint never shows.
import type { EditorId } from "@goat/contracts";
const NO_EDITORS: ReadonlyArray<EditorId> = [];
export function useRemoteOpenState(_environmentId: EnvironmentId | null): RemoteOpenState {
  return LOCAL_EXEC;
}
export function useRemoteCapableEditors(): ReadonlyArray<EditorId> {
  return NO_EDITORS;
}
export async function openRemoteEditorUrl(_url: string): Promise<boolean> {
  return false;
}
export function useRemoteOpenHint(): readonly [seen: boolean, markSeen: () => void] {
  return [true, () => {}] as const;
}
