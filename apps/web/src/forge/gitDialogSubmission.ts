import type { GitStackedAction } from "@goat2/contracts-rs";
import type { DefaultBranchConfirmableAction, GitDialogAction } from "./gitActions.logic";
import type { HostClient } from "../host/client";
import { forgetUsedGitDialogText, keepGitDialogText, readGitDialogText } from "./gitDialogText";
import type { PrTemplateChoice } from "./PrTemplatePicker";

export interface GitActionInput {
  readonly action: GitStackedAction;
  readonly commitMessage?: string;
  readonly featureBranch?: boolean;
  readonly filePaths?: ReadonlyArray<string>;
  readonly prDraft?: boolean;
  readonly prTitle?: string;
  readonly prBody?: string;
  readonly prBaseBranch?: string;
  readonly prTemplatePath?: string;
  readonly prTargetParent?: boolean;
  readonly skipDefaultBranchPrompt?: boolean;
}

export interface PendingDefaultBranchAction extends GitActionInput {
  readonly action: DefaultBranchConfirmableAction;
  readonly branchName: string;
  readonly includesCommit: boolean;
}

/** Build the action before closing the dialog so its selected base and body survive reset. */
export function buildGitDialogSubmission(input: {
  dialog: GitDialogAction | null;
  commitAction: GitStackedAction;
  generation: boolean;
  message: string;
  title: string;
  body: string;
  bodyEdited: boolean;
  base: string;
  targetParent: boolean;
  template: PrTemplateChoice | null;
  draft: boolean;
  featureBranch: boolean;
  filePaths: ReadonlyArray<string> | undefined;
}): GitActionInput | null {
  if (input.dialog === "push") return { action: "push" };
  if (input.dialog !== "commit" && input.dialog !== "create_pr") return null;
  const action = input.dialog === "commit" ? input.commitAction : "create_pr";
  if (input.dialog === "commit" && !input.generation && !input.message.trim()) return null;
  const createsPr = action === "create_pr" || action === "commit_push_pr";
  if (createsPr && !input.generation && !input.title.trim()) return null;
  const sendBody = input.bodyEdited || Boolean(input.body.trim() && (!input.template || !input.generation || input.title.trim()));
  return {
    action,
    ...(input.dialog === "commit" && input.message.trim() ? { commitMessage: input.message } : {}),
    ...(input.dialog === "commit" && input.featureBranch ? { featureBranch: true } : {}),
    ...(input.dialog === "commit" && input.filePaths ? { filePaths: input.filePaths } : {}),
    ...(input.dialog === "create_pr" && input.draft ? { prDraft: true } : {}),
    ...(createsPr && input.title.trim() ? { prTitle: input.title } : {}),
    ...(createsPr && input.base ? { prBaseBranch: input.base } : {}),
    ...(createsPr && input.template ? { prTemplatePath: input.template.path } : {}),
    ...(createsPr && input.targetParent ? { prTargetParent: true } : {}),
    ...(createsPr && sendBody ? { prBody: input.body } : {}),
  };
}

/** After an action succeeded: the kept text it really sent goes. What the host wrote itself, or was typed since, uses none. */
export function forgetSentGitDialogText(client: HostClient | null, scope: string, sent: GitActionInput): void {
  const kept = readGitDialogText(client, scope);
  forgetUsedGitDialogText(client, scope, sent.action);
  const unsent = (typed: string, went: string | undefined) => (typed === went ? "" : typed);
  keepGitDialogText(client, scope, {
    message: unsent(kept.message, sent.commitMessage), title: unsent(kept.title, sent.prTitle), body: unsent(kept.body, sent.prBody),
  });
}
