package si.goat.mobile.features.threads.list

import si.goat.mobile.core.ffi.DirectThreadGroupsUniFfi
import si.goat.mobile.core.ffi.RustFillGroupId
import si.goat.mobile.core.ffi.RustGroupCounts
import si.goat.mobile.core.ffi.RustGroupSummaryPart
import si.goat.mobile.core.ffi.RustMainGroupKind
import si.goat.mobile.core.models.ThreadSummary

/** A project on one machine. */
data class ProjectOnMachine(val environmentId: String, val projectId: String)

/** One project of the project view. The shared core decides which threads it holds, and the order of the projects. */
data class ProjectSection(
    val key: String,
    /** Null for the threads without a project. */
    val label: String?,
    /** The same repository can be a project on several machines. */
    val members: Set<ProjectOnMachine> = emptySet(),
    val threadIds: List<String> = emptyList(),
    /** Tells sections with the same label apart: the machine or the path. */
    val note: String? = null,
)

/** The project view as the person left it. */
data class ProjectViewInput(
    val source: ProjectSectionsSource,
    /** Null until the person, or a long list, closed one. */
    val closedKeys: Set<String>? = null,
    /** How many quiet threads each open project lists. */
    val limits: Map<String, Int> = emptyMap(),
    val homeId: String? = null,
)

/** A thread of the project view. A busy one is listed first, and also while its project is closed. */
internal class ProjectThread(val thread: ThreadSummary, val isBusy: Boolean, val counts: RustGroupCounts)

internal class ProjectBlock(
    val header: ThreadListV2Entry.ProjectHeader,
    val rows: List<ProjectThread>,
    val more: ThreadListV2Entry.ProjectMoreRow?,
)

internal class ProjectBlocks(
    val blocks: List<ProjectBlock>, val closedKeys: Set<String>,
    /** The computers hold back threads of which nobody knows the project yet. */
    val hasMoreOutside: Boolean,
) {
    val showsFailure: Boolean get() = blocks.any { it.more?.paging?.isFailed == true }
}

/** With more projects than this, a long list starts with only the first ones open (web ThreadSidebarProjectsView.tsx). */
private const val OPEN_AT_FIRST = 3
private const val LONG_LIST = 30

/** [pinned] and [snoozed] threads stand outside the projects. Null while nothing is known of the projects. */
internal fun ThreadListV2Input.projectBlocks(
    view: ProjectViewInput, threads: List<ProjectThread>, pinned: List<ThreadSummary>, snoozed: List<ThreadSummary>,
): ProjectBlocks? {
    val byId = threads.associateBy { it.thread.id }
    val projects = projectGrouping.projects.filter { project ->
        (selectedMachineId == null || project.environmentId == selectedMachineId) &&
            (selectedProjectKey == null || projectGrouping.projectKey(project) == selectedProjectKey)
    }
    val input = ProjectSectionsInput(projects, threads.map { it.thread }, snoozed, metadataByThreadId, threadOrder, view.homeId, hostLabelsById)
    val sections = if (isDisjointScope) emptyList() else view.source.sections(input) ?: return null
    val startsShort = sections.size > OPEN_AT_FIRST && threads.size > LONG_LIST && selectedProjectKey == null
    val closed = view.closedKeys ?: if (startsShort) sections.drop(OPEN_AT_FIRST).mapTo(LinkedHashSet()) { it.key } else emptySet()
    val blocks = sections.map { section ->
        block(
            section, section.threadIds.mapNotNull(byId::get), pinned + snoozed,
            isOpen = section.key !in closed, limit = view.limits[section.key] ?: THREAD_LIST_V2_SETTLED_INITIAL_COUNT,
        )
    }
    val inBlocks = blocks.flatMapTo(HashSet()) { it.header.groupIds }
    return ProjectBlocks(blocks, closed, hasMoreOutside = fillScopeOf(this).canLoadMore && fill.groups.any { !it.isRead && it.id !in inBlocks })
}

private fun ThreadListV2Input.block(
    section: ProjectSection, threads: List<ProjectThread>, elsewhere: List<ThreadSummary>, isOpen: Boolean, limit: Int,
): ProjectBlock {
    // A thread of a deleted coordinator is counted under that one, and stands in its project all the same.
    val keys = threads.mapTo(HashSet()) { it.thread.environmentId to metadataByThreadId[it.thread.id]?.groupKey.orEmpty() }
    val scope = fill.scope(selectedMachineId) { section.holds(it) || it.kind != RustMainGroupKind.OTHER && (it.machineId to it.id.groupKey) in keys }
    // A thread without a project can still belong to one by its folder.
    val isWhole = scope.isComplete && fill.groups.none { it.kind == RustMainGroupKind.OTHER && !it.isRead && (selectedMachineId == null || it.machineId == selectedMachineId) }
    val (busy, quiet) = threads.partition { it.isBusy }
    val listed = quiet.filterIndexed { index, row -> isOpen && index < limit || row.thread.id in launched.onScreen }
    val hidden = (quiet.size - limit).coerceAtLeast(0)
    val waitsForFill = hidden == 0
    val count = if (isWhole) threads.size else maxOf(threads.size, countOnMachines(section, threads, elsewhere))
    val paging = ThreadListV2PagingState(
        hiddenCount = hidden,
        isLoading = waitsForFill && scope.isLoading,
        isFailed = waitsForFill && scope.hasFailed,
        canLoadMore = hidden > 0 || scope.isLoading || scope.hasFailed || scope.canLoadMore,
        canShowLess = limit > THREAD_LIST_V2_SETTLED_INITIAL_COUNT && quiet.size > THREAD_LIST_V2_SETTLED_INITIAL_COUNT,
        isAtLeast = !isWhole,
        canFillMore = scope.canLoadMore,
        notShownCount = (count - busy.size - listed.size).coerceAtLeast(0),
    )
    val counts = threads.fold(RustGroupCounts(total = threads.size.toLong())) { sum, row ->
        sum.copy(running = sum.running + row.counts.running, needsYou = sum.needsYou + row.counts.needsYou, unread = sum.unread + row.counts.unread)
    }
    return ProjectBlock(
        header = ThreadListV2Entry.ProjectHeader(
            sectionKey = section.key,
            label = section.label,
            note = section.note,
            count = count,
            isAtLeast = !isWhole,
            parts = DirectThreadGroupsUniFfi.groupSummary(false, counts).filterNot { it is RustGroupSummaryPart.Threads },
            expanded = isOpen,
            disabled = !shelfPreferencesLoaded,
            groupIds = scope.groupIds,
        ),
        rows = busy + listed,
        more = if (isOpen && paging.isVisible) ThreadListV2Entry.ProjectMoreRow(section.key, paging, scope.groupIds) else null,
    )
}

private fun ProjectSection.holds(group: MainGroup): Boolean = when (group.kind) {
    RustMainGroupKind.PROJECT -> ProjectOnMachine(group.machineId, group.projectId.orEmpty()) in members
    RustMainGroupKind.OTHER -> label == null
    else -> false
}

/** What the machines count in the groups of [section], without the threads that stand above or below the projects. */
private fun ThreadListV2Input.countOnMachines(section: ProjectSection, threads: List<ProjectThread>, elsewhere: List<ThreadSummary>): Int {
    // The group without a project also counts threads that stand in one by their folder.
    if (section.label == null) return 0
    val own = fill.groups.filter { (selectedMachineId == null || it.machineId == selectedMachineId) && section.holds(it) }
    val keys = own.mapTo(HashSet()) { it.machineId to it.id.groupKey }
    fun isCounted(thread: ThreadSummary) = thread.environmentId to metadataByThreadId[thread.id]?.groupKey.orEmpty() in keys
    val beside = threads.count { !isCounted(it.thread) } - elsewhere.count(::isCounted)
    return (own.sumOf { it.counts.total } + beside).coerceIn(0L, Int.MAX_VALUE.toLong()).toInt()
}

/** One thread as the header of its project counts it. */
internal fun projectCounts(isUnread: Boolean, needsYou: Boolean, isRunning: Boolean) = RustGroupCounts(
    total = 1L, running = if (isRunning) 1L else 0L, needsYou = if (needsYou) 1L else 0L, unread = if (isUnread) 1L else 0L,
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
