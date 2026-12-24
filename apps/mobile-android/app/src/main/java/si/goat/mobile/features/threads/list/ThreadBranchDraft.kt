package si.goat.mobile.features.threads.list

import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskBranch
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore

/** A new thread that starts where another one works, on its branch and in its worktree (RN `AdaptiveWorkspaceLayout.tsx:732-745`). */
internal data class ThreadBranchDraft(val project: NewTaskProjectRef, val branch: String, val worktreePath: String?) {
    /** Fills the draft before its screen opens. The draft screen keeps what it finds. */
    fun writeTo(store: NewTaskFlowStore, requestId: String) {
        store.update(requestId) {
            it.copy(
                project = project,
                workspaceMode = NewTaskWorkspaceMode.LOCAL,
                selectedBranch = branch,
                worktreePath = worktreePath,
                startFromOrigin = false,
                pullRequestReference = null,
            )
        }
    }

    /**
     * The project folder may be on another branch by now. Then the draft uses the branch's own worktree, or a new
     * worktree from it, so the folder never changes branch behind the person's back (iOS `ThreadBranchDraft.workspace`).
     * A draft the person changed in the meantime stays as it is.
     */
    suspend fun settleWorkspace(client: GoatCoreClient, store: NewTaskFlowStore, requestId: String) {
        if (worktreePath != null) return
        val found = findBranch(client) ?: return
        if (found.current) return
        store.updateExisting(requestId) { draft ->
            val untouched = draft.project == project && draft.selectedBranch == branch && draft.worktreePath == null &&
                draft.workspaceMode == NewTaskWorkspaceMode.LOCAL && !draft.submitting
            when {
                !untouched -> draft
                found.worktreePath.isNullOrBlank() -> draft.copy(workspaceMode = NewTaskWorkspaceMode.WORKTREE)
                else -> draft.copy(worktreePath = found.worktreePath)
            }
        }
    }

    private suspend fun findBranch(client: GoatCoreClient): NewTaskBranch? {
        var cursor: String? = null
        repeat(MAX_BRANCH_PAGES) {
            val page = (client.loadNewTaskBranches(project.environmentId, project.projectId, branch, cursor) as? CoreValueResult.Success)?.value
                ?: return null
            page.branches.firstOrNull { it.name == branch && !it.isRemote }?.let { return it }
            cursor = page.nextCursor?.takeIf { it != cursor } ?: return null
        }
        return null
    }

    companion object {
        private const val MAX_BRANCH_PAGES = 5

        /** Null when the thread has no project to start in; the row then hides the action. */
        fun of(thread: ThreadSummary, metadata: ThreadListItemMetadata?, branch: String): ThreadBranchDraft? {
            val projectId = metadata?.projectId?.takeIf { it.isNotBlank() } ?: return null
            return ThreadBranchDraft(NewTaskProjectRef(thread.environmentId, projectId), branch, metadata.worktreePath?.takeIf { it.isNotBlank() })
        }
    }
}
