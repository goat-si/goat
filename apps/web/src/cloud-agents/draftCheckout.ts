// The new-thread draft's folder and repository, as a cloud start sees them.
import { GOAT2_SCRATCH_PROJECT_ID, newThreadCwd, newThreadProject, type readNewThreadDraft } from "../newThreadDraft.ts";
import { repositoryAddress, type CloudCheckout } from "./cloudCheck.ts";

/** null: the draft has no project, so an agent starts without a repository. */
export function draftCheckout(draft: ReturnType<typeof readNewThreadDraft>): CloudCheckout | null {
  const project = newThreadProject(draft);
  const cwd = draft.workspace.worktreePath ?? newThreadCwd(draft);
  if (!cwd || (project.id === GOAT2_SCRATCH_PROJECT_ID && !draft.namedWorkspace)) return null;
  const { envMode, branch, worktreePath } = draft.workspace;
  return {
    cwd, machine: draft.machine, threadId: null, ...repositoryAddress(project.repositoryIdentity),
    branch: worktreePath === null ? branch : null,
    // A new worktree starts from the branch alone, and so does another branch than the folder's.
    fromFolder: envMode === "local" && (branch === null || worktreePath !== null),
  };
}
