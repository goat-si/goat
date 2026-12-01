// Dedicated inventory scene: no real filesystem operations occur here.
import type { ClientFrame, CommandError, WorktreeInventory, WorktreeInventoryRow, WorktreeRemoval } from "@goat2/contracts-rs";

type RemoveFrame = Extract<ClientFrame, { type: "remove_worktree" }>;
const repository = "/demo/project";
const row = (name: string, patch: Partial<WorktreeInventoryRow> = {}): WorktreeInventoryRow => ({
  path: `${repository}/${name}`, repository, branch: name, main: false, missing: false, managed: true,
  threads: [], dirtyCount: 0, aheadCount: 0, projectId: "project-demo", sizeBytes: 1024 * 1024,
  lastUsedAt: "2026-11-29T12:00:00Z", cleanup: null, ...patch,
});

export function fakeWorktreeInventory(): WorktreeInventory {
  return {
    worktrees: [
      row("main", { path: repository, main: true, managed: false }),
      row("clean", { threads: [{ threadId: "t-clean", title: "Clean work", status: "completed", archived: false, busy: false }], cleanup: { planned: true, reason: "Inactive for 30 days" } }),
      row("manual", { managed: false, dirtyCount: 3, aheadCount: 2 }),
      row("missing", { missing: true, sizeBytes: null, lastUsedAt: null, cleanup: null, threads: [{ threadId: "t-missing", title: "Missing worktree", status: "completed", archived: false, busy: false }] }),
      row("busy", { threads: [{ threadId: "t-busy", title: "Running work", status: "running", archived: false, busy: true }] }),
      row("dirty", { dirtyCount: 2, aheadCount: 1, threads: [{ threadId: "t-dirty", title: "Local changes", status: "idle", archived: false, busy: false }] }),
    ],
    snapshots: ["t-missing", "t-clean"].map((threadId, index) => ({
      threadId, worktreePath: `${repository}/${index === 0 ? "missing" : "clean"}`, branch: index === 0 ? "missing" : "clean", baseRef: "main", headSha: "abc123", snapshotRef: `refs/goat/snapshots/${threadId}`, snapshotSha: "def456", createdAt: "2026-11-28T12:00:00Z", restoredAt: null, reason: "cleanup",
    })),
    truncated: false,
  };
}

export function fakeRemoveWorktree(inventory: WorktreeInventory, frame: RemoveFrame): { value: WorktreeRemoval } | { error: CommandError } {
  const refuse = (reason: string, message: string, code: CommandError["code"] = "failed_precondition") => ({ error: { code, reason, message, retryable: false } });
  if ((frame.path === undefined) === (frame.threadId === undefined)) return refuse("invalid_request", "Specify a path or a thread.", "invalid_request");
  const index = inventory.worktrees.findIndex(row => frame.path !== undefined ? row.path === frame.path : row.threads.some(thread => thread.threadId === frame.threadId));
  const found = inventory.worktrees[index];
  if (!found || found.missing) return refuse(frame.threadId !== undefined && !found ? "thread_not_found" : "not_a_worktree", "This worktree is missing.", "not_found");
  if (found.main) return refuse("main_checkout", "The main checkout cannot be removed.");
  if (found.threads.some(thread => thread.busy)) return refuse("busy", "A thread is using this worktree.", "conflict");
  if (!frame.force && ((found.dirtyCount ?? 0) > 0 || (found.aheadCount ?? 0) > 0)) return refuse("unsaved_work", "This worktree has local changes or commits.");
  inventory.worktrees.splice(index, 1);
  return { value: { removed: true, branch: found.branch, branchDeleted: !!frame.deleteBranch, notes: [], recoverablePath: null } };
}
