package si.goat.mobile.core.ffi

/**
 * Kotlin side of thread_list_ffi.rs: the groups of the main thread list, the background fill that reads them whole, and the order of its
 * threads. Implemented by DirectThreadListUniFfi in src/uniffiDirect (the Rust library) and src/uniffiStub (a JVM without it).
 */
interface ThreadListFfi {
    fun fillPlanner(): RustFillPlanner

    /** The places of [threads] in the order of the Threads shelf and of a project section. Other sections keep their own. */
    fun orderThreads(threads: List<RustOrderedThread>, order: RustThreadOrder): List<Int>

    /** False on a JVM without the Rust library, which has no rule for the projects. */
    val hasProjectSections: Boolean

    /** The sections of the list by project: projects from the newest, then folders by name, then threads without a project. */
    fun projectSections(
        projects: List<RustSectionProject>, threads: List<RustSectionThread>, machines: List<RustSectionMachine>, order: RustThreadOrder,
    ): List<RustProjectSection>
}

enum class RustMainGroupKind {
    PROJECT,

    /** Threads without a project. */
    OTHER,

    /** Threads of one bot. No project's counts include them. */
    BOT,

    /** Threads whose launcher is archived or deleted. Subagents, side chats and delegated tasks among them have no row of their own. */
    OWNER_MISSING,
}

/** A group whose threads can have a row in the main list. The counts include settled and snoozed threads. */
data class RustMainGroup(
    val groupKey: String,
    val kind: RustMainGroupKind,
    val projectId: String? = null,
    val botId: String? = null,
    val counts: RustGroupCounts = RustGroupCounts(),
    val latestActivityMs: Long? = null,
    /** Where the counts end, for a read of the whole group. */
    val latestSeq: Long = 0L,
)

/** The groups of the main list on one machine that has reported them. */
data class RustMainGroups(
    /** Null for the paired host. */
    val nodeId: String?,
    /** The machine is offline and these are its last known counts. */
    val isStale: Boolean,
    /** When false, a number made from these groups is not exact. */
    val hasEveryGroup: Boolean,
    /** Whether at least every group of a project, a bot or no project was reported. */
    val hasAllTopLevel: Boolean,
    val groups: List<RustMainGroup>,
    val epoch: String? = null,
)

data class RustFillGroupId(
    /** The paired host to ask. */
    val hostId: String,
    /** The linked machine, null for the paired host itself. */
    val nodeId: String?,
    val groupKey: String,
)

data class RustFillGroup(
    val id: RustFillGroupId,
    /** The same for a machine that is paired and also linked to another host. Its first group is read, others are not. */
    val machineId: String,
    val total: Long,
    val latestActivityMs: Long?,
    val isOwnerMissing: Boolean,
    /** The machine or its paired host cannot be asked now. */
    val isStale: Boolean,
)

/** A page to ask for. Hand [token] back with the answer. */
data class RustFillRead(val token: Long, val id: RustFillGroupId, val pageJson: String)

/** A group that was read to its end, with every thread it holds. */
data class RustFilledGroup(val id: RustFillGroupId, val threadIds: List<String>)

data class RustFillStatus(
    /** Every thread of the main list was read. Only then is a number made from it exact. */
    val isComplete: Boolean = false,
    val isLoading: Boolean = false,
    val hasFailed: Boolean = false,
    /** Pages past the limit wait for [RustFillPlanner.loadMore]. */
    val canLoadMore: Boolean = false,
)

enum class RustFillState { OPEN, READING, FAILED, DONE }

/** Reads every group of the main list in the background, once per connection. One for the list, over all paired hosts. */
interface RustFillPlanner {
    fun setGroups(groups: List<RustFillGroup>, hasEveryRow: Boolean)
    fun restartHost(hostId: String)
    fun restartMachine(hostId: String, nodeId: String?)
    fun nextReads(): List<RustFillRead>

    /** The end of a page. Returns the group when this was its last one. */
    fun finishRead(token: Long, threadIds: List<String>, nextCursor: String?, oldestMs: Long?): RustFilledGroup?
    fun failRead(token: Long)

    /** Past the limit: the next page of these groups, or of the group with the newest unread threads when there are none. */
    fun loadMore(only: List<RustFillGroupId>)
    fun retry()
    fun status(): RustFillStatus
    fun groupStates(): Map<RustFillGroupId, RustFillState>
}

enum class RustThreadOrder { LAST_ACTIVITY, CREATED }

/** The repository of a project, field by field as in its `repositoryIdentity`. */
data class RustSectionRepository(
    val canonicalKey: String, val displayName: String?, val name: String?, val rootPath: String?, val originKey: String?, val originName: String?,
)

/** A project of a machine. Null is the paired host. */
data class RustSectionProject(
    val nodeId: String?, val id: String, val title: String, val hasCustomTitle: Boolean, val workspaceRoot: String, val repository: RustSectionRepository?,
    val createdMs: Long?, val updatedMs: Long?,
)

/** A thread that has a row, by the words of its card. */
data class RustSectionThread(
    val id: String, val nodeId: String?, val projectId: String?, val workspaceRoot: String?, val cwd: String, val worktreePath: String?,
    /** The card says whether the thread works in a git checkout. [mainRoot] is null when it does not. */
    val hasCheckout: Boolean, val mainRoot: String?,
    val repositoryKey: String?, val rootCommitSha: String?, val isSnoozed: Boolean, val createdMs: Long?, val updatedMs: Long?, val latestUserMessageMs: Long?,
)

data class RustSectionMachine(val nodeId: String, val name: String)

enum class RustProjectSectionKind { PROJECT, FOLDER, NO_PROJECT }

data class RustSectionProjectRef(val nodeId: String?, val projectId: String)

data class RustProjectSection(
    val key: String, val kind: RustProjectSectionKind, val label: String, val machineName: String?, val pathHint: String?,
    val projects: List<RustSectionProjectRef>, val threadIds: List<String>,
)

/** What places a thread. A time is null when the card has none. */
data class RustOrderedThread(val id: String, val createdMs: Long?, val updatedMs: Long?)
