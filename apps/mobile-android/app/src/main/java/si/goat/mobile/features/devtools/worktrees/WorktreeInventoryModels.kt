package si.goat.mobile.features.devtools.worktrees

import java.util.Locale
import si.goat.mobile.features.devtools.CoreValueResult

enum class ThreadWorkspaceState(val wireValue: String) {
    PRESENT("present"),
    CLEANED("cleaned"),
    MISSING("missing"),
    NONE("none"),
    UNKNOWN("unknown"),
    ;

    companion object {
        fun fromWire(raw: String?): ThreadWorkspaceState = when (raw?.trim()?.lowercase(Locale.ROOT)) {
            "present" -> PRESENT
            "cleaned" -> CLEANED
            "missing" -> MISSING
            "none" -> NONE
            else -> UNKNOWN
        }
    }
}

data class WorktreeBuildArtifacts(
    val folders: List<String>,
    val bytes: Long? = null,
    val dsymCount: Int = 0,
)

data class WorktreeInventoryThread(
    val threadId: String,
    val title: String,
    val status: String,
    val archived: Boolean = false,
    val busy: Boolean = false,
)

data class WorktreeInventoryCleanup(
    val planned: Boolean,
    val reason: String,
)

data class WorktreeInventoryRow(
    val path: String,
    val repository: String,
    val branch: String? = null,
    val main: Boolean = false,
    val missing: Boolean = false,
    val managed: Boolean = false,
    val threads: List<WorktreeInventoryThread> = emptyList(),
    val dirtyCount: Int? = null,
    val aheadCount: Int? = null,
    val projectId: String? = null,
    val sizeBytes: Long? = null,
    val lastUsedAt: String? = null,
    val cleanup: WorktreeInventoryCleanup? = null,
    val buildArtifacts: WorktreeBuildArtifacts? = null,
) {
    /** The host always refuses the main checkout and a busy thread's worktree (remove_host.rs). */
    val removable: Boolean get() = !main && !busy

    val busy: Boolean get() = threads.any { it.busy }

    /** Made by a person with git, so automatic cleanup leaves it alone. */
    val manual: Boolean get() = !main && !managed

    fun matches(query: String): Boolean {
        val needle = query.trim()
        return needle.isEmpty() || path.contains(needle, ignoreCase = true) || branch?.contains(needle, ignoreCase = true) == true
    }
}

/** The host's answer to `remove_worktree` (`WorktreeRemoval`, worktree_inventory.rs). */
data class WorktreeRemoval(val removed: Boolean, val branch: String? = null)

data class WorktreeSnapshot(
    val threadId: String,
    val worktreePath: String,
    val branch: String? = null,
    val baseRef: String? = null,
    val headSha: String = "",
    val snapshotRef: String = "",
    val snapshotSha: String = "",
    val createdAt: String = "",
    val reason: String = "",
)

data class WorktreeSnapshotRow(
    val snapshot: WorktreeSnapshot,
    val restoredAt: String? = null,
)

data class WorktreeInventory(
    val worktrees: List<WorktreeInventoryRow>,
    val snapshots: List<WorktreeSnapshotRow>,
    val truncated: Boolean = false,
)

data class ThreadWorkspaceStatus(
    val threadId: String,
    val state: ThreadWorkspaceState,
    val worktreePath: String? = null,
    val branch: String? = null,
    val snapshot: WorktreeSnapshot? = null,
    val setupIncomplete: Boolean? = null,
    val recreatable: Boolean? = null,
)

enum class WorktreeInventoryFilter { ALL, MANAGED, DIRTY, CLEANUP_PLANNED }

/**
 * The thread a worktree list was opened from. A machine lists its worktrees only to a phone connected to it, so for a
 * [relayed] thread there is just the thread's own worktree.
 */
data class WorktreeThreadScope(val environmentId: String, val threadId: String, val relayed: Boolean)

/** Host RPC seam for Worktree Inventory (`list_worktrees`, `get_thread_workspace_status`, `remove_worktree`). */
interface WorktreeInventoryHostCalls {
    suspend fun listWorktrees(
        environmentId: String? = null,
        repoPath: String? = null,
    ): CoreValueResult<WorktreeInventory>

    suspend fun getThreadWorkspaceStatus(
        environmentId: String,
        threadId: String,
    ): CoreValueResult<ThreadWorkspaceStatus>

    /** Removes the worktree at [path]. Without [force] unsaved work is refused with [REASON_UNSAVED_WORK]. */
    suspend fun removeWorktree(
        environmentId: String?,
        path: String,
        force: Boolean,
    ): CoreValueResult<WorktreeRemoval>

    /** Removes the worktree of a thread, also of one on a machine reached through another (`remoteRemoveWorktree`). */
    suspend fun removeThreadWorktree(
        environmentId: String,
        threadId: String,
        force: Boolean,
    ): CoreValueResult<WorktreeRemoval> =
        CoreValueResult.Failure("This machine cannot remove the worktree.", isUnavailable = true, errorCode = "not_available")

    companion object {
        const val REASON_UNSAVED_WORK = "unsaved_work"
    }
}
