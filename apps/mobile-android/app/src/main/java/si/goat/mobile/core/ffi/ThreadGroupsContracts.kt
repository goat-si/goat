package si.goat.mobile.core.ffi

/**
 * Kotlin side of thread_groups_ffi.rs and external_jobs_ffi.rs. Order, filters, paging state and request JSON come from there.
 * Implemented by DirectThreadGroupsUniFfi in src/uniffiDirect (the Rust library) and src/uniffiStub (a JVM without it).
 */
interface ThreadGroupsFfi {
    /** The parts of a group's line in shown order. Empty when a group that is not a job has no threads. */
    fun groupSummary(isJob: Boolean, counts: RustGroupCounts): List<RustGroupSummaryPart>

    /** `projectPage` of the first cards request. Pass no capabilities before the host's hello. */
    fun initialCardsPageJson(capabilities: List<String>): String

    /** `projectPage` for one page of a group. [nodeId] only names a linked machine. */
    fun groupPageJson(groupKey: String, nodeId: String?, filter: RustGroupPageFilter, before: String?): String

    /** The `subId` for a page of an open sheet. The shared core does not save the cards that answer it. */
    fun sheetPageSubId(unique: String): String

    /** Parameters of `external_job_detail`. */
    fun jobDetailParamsJson(jobId: String, completedCursor: String?): String

    /** Parameters of `external_job_list` for the jobs that ended. */
    fun pastJobsParamsJson(cursor: String?): String

    /** Reads `externalJobList` of a `command_result`. Null when it cannot be read. */
    fun parseJobListJson(listJson: String): RustJobListPage?

    /** Parameters of `mark_group_read` for a group as it was on screen at the tap. Counts that were not drawn yet can hold unseen news. */
    fun markGroupReadParamsJson(shown: RustThreadGroup, machineName: String?): String

    fun threadGroups(): RustThreadGroups
    fun groupSheet(): RustGroupSheet
    fun externalJobs(): RustExternalJobs
    fun jobSheet(jobId: String): RustJobSheet
}

data class RustGroupCounts(val total: Long = 0L, val running: Long = 0L, val needsYou: Long = 0L, val unread: Long = 0L)

sealed interface RustGroupSummaryPart {
    data class Threads(val count: Long) : RustGroupSummaryPart
    data class NeedsYou(val count: Long) : RustGroupSummaryPart
    data class Running(val count: Long) : RustGroupSummaryPart
    data class Unread(val count: Long) : RustGroupSummaryPart
    data object Job : RustGroupSummaryPart
}

enum class RustGroupPageFilter { ALL, ACTIVE, COMPLETED }

enum class RustGroupFilter { RUNNING, UNREAD, ALL }

/** The threads one thread started, as their machine counts them. */
data class RustThreadGroup(
    val nodeId: String?,
    val groupKey: String,
    val ownerThreadId: String,
    val ownerNodeId: String?,
    val counts: RustGroupCounts,
    /** Where these counts end. */
    val epoch: String,
    val latestSeq: Long,
    /** The machine is offline and these are its last known counts. */
    val isStale: Boolean,
)

/** The group counts of one paired host and the machines linked to it. */
interface RustThreadGroups {
    /** Takes a `group_rollups` frame. False when it changed nothing. */
    fun applyFrameJson(frameJson: String): Boolean
    fun clearMachine(nodeId: String?)
    fun clear()

    /** Until the machine has reported its counts, a count of zero is not known to be true. */
    fun isKnown(nodeId: String?): Boolean
    fun threadGroups(nodeId: String?): List<RustThreadGroup>

    /** The groups of the main list, by machine that has reported them. */
    fun mainGroups(): List<RustMainGroups>
}

/** What orders and filters a thread in a sheet. */
data class RustSheetThread(
    val machineId: String,
    val threadId: String,
    val running: Boolean = false,
    val needsYou: Boolean = false,
    val unread: Boolean = false,
    val archived: Boolean = false,
    val updatedAtMs: Long = 0L,
    val cardSeq: Long = 0L,
)

data class RustSheetThreadKey(val machineId: String, val threadId: String)

/** A page to ask for. Hand [token] back with the answer. */
data class RustSheetLoad(val token: Long, val cursor: String?)

data class RustGroupSheetView(
    val threads: List<RustSheetThreadKey>,
    val loaded: Int,
    val remaining: Int,
    val hasMore: Boolean,
    val isLoading: Boolean,
    val loadFailed: Boolean,
)

/** One open sheet of a group. Close it when it is dismissed. */
interface RustGroupSheet {
    fun view(filter: RustGroupFilter): RustGroupSheetView
    fun beginLoad(): RustSheetLoad?

    /** False when it is not the page being waited for. Drop its threads then. */
    fun finishLoad(token: Long, threads: List<RustSheetThread>, nextCursor: String?, remaining: Int): Boolean
    fun failLoad(token: Long): Boolean
    fun upsert(threads: List<RustSheetThread>)
    fun remove(key: RustSheetThreadKey)
    fun close()
}

enum class RustJobStatus { NEEDS_YOU, RUNNING, FAILED, DONE }

data class RustExternalJob(
    val jobId: String,
    val title: String,
    val clientLabel: String,
    /** Picks the client's icon. Unknown kinds get the general one. */
    val clientKind: String,
    val repo: String?,
    val branch: String?,
    val updatedAt: String,
    val status: RustJobStatus,
    val counts: RustGroupCounts,
    val failed: Long,
    val unavailable: Long,
)

enum class RustJobThreadPlace { OWN_ROW, ACTIVE_JOB, ENDED_JOB }

data class RustJobListPage(val jobs: List<RustExternalJob>, val total: Long, val nextCursor: String?)

/** The external jobs of one host. */
interface RustExternalJobs {
    /** `host_status.externalJobs`. Send no job request while this is false. */
    fun setSupported(supported: Boolean)
    fun isSupported(): Boolean

    /** Takes an `external_jobs` frame. Returns the jobs whose open sheet must refresh, or null when it was not taken. */
    fun applyFrameJson(frameJson: String): List<String>?
    fun disconnected()

    /** In shown order. */
    fun active(): List<RustExternalJob>

    /** How many jobs of the host ended. */
    fun pastTotal(): Long

    /** [quiet] means the thread neither runs nor needs the person. */
    fun place(jobId: String?, quiet: Boolean, pinned: Boolean): RustJobThreadPlace
}

data class RustJobPullRequest(val number: Int, val url: String, val state: String, val title: String, val isDraft: Boolean)

data class RustJobArtifact(val artifactId: String, val title: String, val kind: String)

/** What a job sheet shows. Threads are the host's cards as JSON, for the app's own card parser. */
data class RustJobSheetView(
    val job: RustExternalJob?,
    val needsYou: List<String>,
    val running: List<String>,
    /** The job has more active threads than these. */
    val activeTruncated: Boolean,
    val completed: List<String>,
    val pullRequests: List<RustJobPullRequest>,
    val artifacts: List<RustJobArtifact>,
    val hasMore: Boolean,
    val isLoading: Boolean,
    val loadFailed: Boolean,
    /** The job changed while something was loading. Call [RustJobSheet.beginRefresh] again. */
    val wantsRefresh: Boolean,
)

/** One open job sheet. Close it when it is dismissed. */
interface RustJobSheet {
    fun view(): RustJobSheetView
    fun beginRefresh(): RustSheetLoad?
    fun beginMore(): RustSheetLoad?

    /** Takes `externalJobDetail` of a `command_result`. An answer that cannot be read counts as failed. */
    fun finishLoadJson(token: Long, detailJson: String): Boolean
    fun failLoad(token: Long): Boolean
    fun close()
}
