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
)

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

/** Host RPC seam for Worktree Inventory and Thread Workspace Status (`list_worktrees`, `get_thread_workspace_status`). */
interface WorktreeInventoryHostCalls {
    suspend fun listWorktrees(
        environmentId: String? = null,
        repoPath: String? = null,
    ): CoreValueResult<WorktreeInventory>

    suspend fun getThreadWorkspaceStatus(
        environmentId: String,
        threadId: String,
    ): CoreValueResult<ThreadWorkspaceStatus>
}
