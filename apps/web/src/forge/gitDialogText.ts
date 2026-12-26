// What a person typed into the Git dialogs and has not used yet, per thread and repository, until the page reloads.
// It waits with the other forms' text (ui-state/keptText.ts), so it stays with its owner through a host restart.
// The dialogs' other choices (files, base, template, draft, the action itself) are not kept: they start fresh.
import type { GitStackedAction } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client";
import { createKeptStore, keptPlace, keptStoreOf } from "../ui-state/keptText";

export interface GitDialogText {
  readonly message: string;
  readonly title: string;
  readonly body: string;
}

const NOTHING: GitDialogText = { message: "", title: "", body: "" };
const withoutClient = createKeptStore<unknown>();
const storeOf = (client: HostClient | null) => (client ? keptStoreOf(client) : withoutClient);
const placeOf = (scope: string) => keptPlace("git-dialog", scope);

export function readGitDialogText(client: HostClient | null, scope: string): GitDialogText {
  return (storeOf(client).get(placeOf(scope)) as GitDialogText | undefined) ?? NOTHING;
}

/** Keeps the given parts and leaves the others. An empty part forgets what it held. */
export function keepGitDialogText(client: HostClient | null, scope: string, parts: Partial<GitDialogText>): void {
  storeOf(client).update(placeOf(scope), (current) => {
    const next = { ...((current as GitDialogText | undefined) ?? NOTHING), ...parts };
    return next.message || next.title || next.body ? next : undefined;
  });
}

/** After an action succeeded: a commit has used the message, a new pull request the title and description. */
export function forgetUsedGitDialogText(client: HostClient | null, scope: string, action: GitStackedAction): void {
  keepGitDialogText(client, scope, {
    ...(action === "commit" || action === "commit_push" || action === "commit_push_pr" ? { message: "" } : {}),
    ...(action === "create_pr" || action === "commit_push_pr" ? { title: "", body: "" } : {}),
  });
}
