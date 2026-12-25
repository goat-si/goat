import type { GitStackedAction, GitStatusResult } from "@goat2/contracts-rs";
import type { useWebT } from "../i18n/index";
import type { GitDialogAction } from "./gitActions.logic";

/**
 * What a Git dialog says it does. The commit dialog names every step its click runs, in the words of the action that
 * opened it. The help promises to write an empty text only while the host can (generation); without that it says what
 * the person has to type.
 */
export function gitDialogCopy(t: ReturnType<typeof useWebT>, { dialog, commitAction, generation, kind, gitStatus }: {
  readonly dialog: GitDialogAction | null;
  readonly commitAction: GitStackedAction;
  readonly generation: boolean;
  /** PR, or MR on GitLab. */
  readonly kind: string;
  readonly gitStatus: GitStatusResult | null;
}): { readonly title: string; readonly help: string; readonly submit: string; readonly newBranch: string } {
  const branch = gitStatus?.refName ?? t("forge.currentBranch");
  const newBranch = t("forge.commitNewBranch");
  if (dialog === "push") {
    const count = gitStatus?.aheadCount ?? 0;
    return { title: t("forge.pushCommits"), help: t(count === 1 ? "forge.pushDescriptionOne" : "forge.pushDescriptionOther", { count, branch }), submit: t("forge.push"), newBranch };
  }
  if (dialog === "create_pr") {
    const title = t("forge.createKind", { kind });
    return { title, help: t(generation ? "forge.createDescription" : "forge.createDescriptionTyped", { kind, branch }), submit: title, newBranch };
  }
  if (commitAction === "commit_push_pr") {
    const title = t("forge.commitPushKind", { kind });
    return { title, help: t(generation ? "forge.commitPushKindHelp" : "forge.commitPushKindHelpTyped", { kind }), submit: title, newBranch: t("forge.commitPushKindNewBranch", { kind }) };
  }
  if (commitAction === "commit_push") {
    const title = t("forge.commitPush");
    return { title, help: t(generation ? "forge.commitPushHelp" : "forge.commitPushHelpTyped"), submit: title, newBranch: t("forge.commitPushNewBranch") };
  }
  return { title: t("forge.commitChanges"), help: t(generation ? "forge.commitHelp" : "forge.commitHelpTyped"), submit: t("common.developerCommit"), newBranch };
}
