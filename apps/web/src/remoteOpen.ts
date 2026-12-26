// Seam (lane F, wp7 / Wave 3-3): replaces v1 apps/web/src/remoteOpen.ts @916b5cc.
// GOAT 2's host runs on this machine: opening resolves to local-exec when an environment is active,
// and remote-capable editors reflect the live desktop editor discovery snapshot.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { EDITORS, type EditorId, type EnvironmentId } from "@goat2/contracts";
import { safeHttpUrl } from "./safeHttpUrl.ts";
import { useDesktopAvailableEditors } from "./state/shell";
import { useRemoteThreadMachine } from "./remote/RemoteSurfaceNotice";
import { useTimelineThreadId } from "./timeline/threadContext";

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
const REMOTE_UNAVAILABLE: RemoteOpenState = { mode: "remote-unavailable" };
const RESOLVED_LOCAL: RemoteOpenResolution = { state: LOCAL_EXEC, isResolved: true };
const RESOLVED_REMOTE_UNAVAILABLE: RemoteOpenResolution = { state: REMOTE_UNAVAILABLE, isResolved: true };
const UNRESOLVED_LOCAL: RemoteOpenResolution = { state: LOCAL_EXEC, isResolved: false };

const REMOTE_CAPABLE_EDITOR_IDS = new Set<EditorId>(
  EDITORS.filter((editor) => "remoteScheme" in editor && Boolean(editor.remoteScheme)).map((editor) => editor.id),
);

export function resolveRemoteOpenState(_input: object): RemoteOpenState {
  return LOCAL_EXEC;
}

export function useRemoteOpenResolution(environmentId: EnvironmentId | null): RemoteOpenResolution {
  const threadId = useTimelineThreadId();
  const isRemoteThread = useRemoteThreadMachine(threadId) !== null;
  if (isRemoteThread) return RESOLVED_REMOTE_UNAVAILABLE;
  return environmentId !== null ? RESOLVED_LOCAL : UNRESOLVED_LOCAL;
}

export function useRemoteOpenState(_environmentId: EnvironmentId | null): RemoteOpenState {
  const threadId = useTimelineThreadId();
  const isRemoteThread = useRemoteThreadMachine(threadId) !== null;
  return isRemoteThread ? REMOTE_UNAVAILABLE : LOCAL_EXEC;
}

export function useRemoteCapableEditors(): ReadonlyArray<EditorId> {
  const { editors } = useDesktopAvailableEditors();
  return editors.filter((editorId) => REMOTE_CAPABLE_EDITOR_IDS.has(editorId));
}

const ALLOWED_REMOTE_OPEN_SCHEMES = new Set<string>([
  "http:",
  "https:",
  ...EDITORS.flatMap((editor) =>
    "remoteScheme" in editor && editor.remoteScheme ? [`${editor.remoteScheme.toLowerCase()}:`] : [],
  ),
]);

export function isAllowedRemoteEditorUrl(rawUrl: string): boolean {
  const trimmed = rawUrl.trim();
  if (trimmed.length === 0) return false;
  try {
    const parsed = new URL(trimmed);
    return ALLOWED_REMOTE_OPEN_SCHEMES.has(parsed.protocol.toLowerCase());
  } catch {
    return false;
  }
}

export async function openRemoteEditorUrl(url: string): Promise<boolean> {
  if (typeof window === "undefined" || !isAllowedRemoteEditorUrl(url)) return false;
  const safeWebUrl = safeHttpUrl(url);
  const openExternal = window.goat2Desktop?.openExternal;
  if (safeWebUrl && typeof openExternal === "function") {
    return openExternal(safeWebUrl).catch(() => false);
  }
  window.open(url, "_blank", "noopener,noreferrer");
  return true;
}

export function useRemoteOpenHint(): readonly [seen: boolean, markSeen: () => void] {
  return [true, () => {}] as const;
}
