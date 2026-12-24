// The Git steps of a handoff, on the machine that has the folder. Each press sends its own request.
import type { CommandResult } from "../host/wire.ts";
import type { HostClient } from "../host/client.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { webT } from "../i18n/index.ts";
import { notifyWorkspaceMutation } from "../forge/vcsLiveWatch.ts";
import { checkoutGoat2Branch, createGoat2Branch } from "../state/vcsOps.ts";
import { readGitStatus, type CloudCheckout } from "./cloudCheck.ts";
import { HandoffStepError, type HandoffPort } from "./cloudHandoff.ts";
import "../i18n/groups/cloudAgents.ts";

/** The commit a failed action made before it failed (git_ops.rs git_run_action: details.completed). */
function madeCommit(details: unknown): string | null {
  const sha = (details as { readonly completed?: { readonly commit?: { readonly commitSha?: unknown } } } | null | undefined)?.completed?.commit?.commitSha;
  return typeof sha === "string" && sha !== "" ? sha : null;
}
const failed = (result: CommandResult) => new HandoffStepError(localizeHostError(result.error?.message ?? webT("cloudAgents.handoff.gitFailed")), madeCommit(result.error?.details));

export function handoffPort(client: HostClient, checkout: CloudCheckout, root: () => string): HandoffPort {
  const machine = checkout.machine ? { machine: checkout.machine } : {};
  // Without a thread, the host asks for the reason of a Git write.
  const scope = checkout.threadId ? { threadId: checkout.threadId, ...machine } : { cwdOnlyIntent: "local_draft" as const, ...machine };
  const act = async (body: { readonly action: "commit_push" | "push"; readonly commitMessage?: string; readonly filePaths?: string[]; readonly featureBranch?: boolean; readonly branchName?: string }) => {
    try {
      const result = await client.command({ type: "git_run_action", cwd: checkout.cwd, ...scope, ...body });
      if (!result.ok || !result.value?.gitAction) throw failed(result);
      return result.value.gitAction;
    } finally {
      notifyWorkspaceMutation(checkout.cwd, checkout.machine?.nodeId);
    }
  };
  return {
    async status() {
      const answer = await readGitStatus(client, checkout);
      if (!answer.ok) throw new Error(answer.message);
      return answer.value;
    },
    createBranch: async (branch) => (await createGoat2Branch({ cwd: checkout.cwd, branch, checkout: true, ...scope })).commitSha,
    commitAndPush: ({ branch, paths, message }) =>
      act({ action: "commit_push", commitMessage: message, filePaths: [...paths], featureBranch: true, branchName: branch }),
    push: () => act({ action: "push" }),
    checkout: async (branch) => (await checkoutGoat2Branch({ cwd: checkout.cwd, branch, ...scope })).commitSha,
    async list(folder) {
      const result = await client.workspaceListEntries(root(), folder, checkout.threadId ? { threadId: checkout.threadId, ...machine } : undefined);
      const listing = result.value?.workspaceListing;
      if (!result.ok || !listing || listing.truncated) throw failed(result);
      return listing.entries;
    },
  };
}
