package si.goat.mobile.features.threads.list

import si.goat.mobile.core.ffi.RustFillGroupId

/** The project view as the person left it. The shared core makes the projects and their rows (partition_projects.rs). */
data class ProjectViewInput(
    /** Null until the person, or a long list, closed one. */
    val closedKeys: Set<String>? = null,
    /** How many quiet threads each open project lists. */
    val limits: Map<String, Int> = emptyMap(),
    val homeId: String? = null,
)

/** What a tap on the last row of a project asks for. */
internal class ProjectMore(val addsRows: Boolean, val retries: Boolean, val reads: List<RustFillGroupId>?) {
    companion object {
        fun of(row: ThreadListV2Entry.ProjectMoreRow): ProjectMore {
            if (row.paging.isFailed) return ProjectMore(addsRows = false, retries = true, reads = null)
            val endsHere = row.paging.canFillMore && row.paging.hiddenCount < PROJECT_THREAD_PAGE_COUNT
            return ProjectMore(addsRows = true, retries = false, reads = row.groupIds.takeIf { endsHere })
        }
    }
}
