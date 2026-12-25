// What a person typed into the Git dialogs and has not used yet, per thread and repository, until the page reloads.
// The dialogs' other choices (files, base, template, draft, the action itself) are not kept: they start fresh.
import type { HostClient } from "../host/client";

export interface GitDialogText {
  readonly message: string;
  readonly title: string;
  readonly body: string;
}

const NOTHING: GitDialogText = { message: "", title: "", body: "" };
const WITHOUT_CLIENT = {};
/** By host client, which is made anew for another account or host. */
const kept = new WeakMap<object, Map<string, GitDialogText>>();

export function readGitDialogText(client: HostClient | null, scope: string): GitDialogText {
  return kept.get(client ?? WITHOUT_CLIENT)?.get(scope) ?? NOTHING;
}

/** Keeps the given parts and leaves the others. An empty part forgets what it held. */
export function keepGitDialogText(client: HostClient | null, scope: string, parts: Partial<GitDialogText>): void {
  const owner = client ?? WITHOUT_CLIENT;
  const scopes = kept.get(owner) ?? new Map<string, GitDialogText>();
  kept.set(owner, scopes);
  const next = { ...readGitDialogText(client, scope), ...parts };
  if (next.message || next.title || next.body) scopes.set(scope, next);
  else scopes.delete(scope);
}
