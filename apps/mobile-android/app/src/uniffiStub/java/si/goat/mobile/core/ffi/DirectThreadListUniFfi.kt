package si.goat.mobile.core.ffi

import org.json.JSONObject

/**
 * Stands in for thread_list_ffi.rs on a JVM without the Rust library. An app never contains it. ThreadOrderVectorsTest and FillPlannerTest
 * run against both.
 */
internal object DirectThreadListUniFfi : ThreadListFfi {
    override fun fillPlanner(): RustFillPlanner = FillPlannerStandIn()

    override val hasProjectSections = false
    override fun projectSections(
        projects: List<RustSectionProject>, threads: List<RustSectionThread>, machines: List<RustSectionMachine>, order: RustThreadOrder,
    ): List<RustProjectSection> = error("The rule for the projects is only in the Rust library.")

    /** domains/thread_groups/thread_order.rs. */
    override fun orderThreads(threads: List<RustOrderedThread>, order: RustThreadOrder): List<Int> {
        fun time(thread: RustOrderedThread) = if (order == RustThreadOrder.CREATED) thread.createdMs ?: thread.updatedMs else thread.updatedMs
        val newestFirst = Comparator<Int> { left, right ->
            val a = threads[left]
            val b = threads[right]
            if (time(a) == null && time(b) == null) return@Comparator 0
            compareValues(time(b), time(a)).takeIf { it != 0 } ?: compareValues(b.updatedMs, a.updatedMs).takeIf { it != 0 } ?: a.id.compareTo(b.id)
        }
        return threads.indices.sortedWith(newestFirst)
    }
}

/** domains/thread_groups/list_fill.rs. */
internal class FillPlannerStandIn : RustFillPlanner {
    private class Entry(var group: RustFillGroup) {
        var state = RustFillState.OPEN
        var token = 0L
        var before: String? = null
        var oldestMs: Long? = null
        val threadIds = LinkedHashSet<String>()
        var isWanted = false

        val canRead get() = state == RustFillState.OPEN && !group.isStale
        val nextPage get() = (group.total - threadIds.size).coerceIn(1L, PAGE)
        val asked get() = threadIds.size + if (state == RustFillState.READING) nextPage else 0L
    }

    private var entries = LinkedHashMap<RustFillGroupId, Entry>()
    private var hasEveryRow = false
    private var lastToken = 0L

    /** The group whose unread threads can be newest comes first, one of unknown age before it. */
    private val place = compareBy<Entry> { it.group.isOwnerMissing }.thenBy { (it.oldestMs ?: it.group.latestActivityMs) != null }
        .thenByDescending { it.oldestMs ?: it.group.latestActivityMs ?: 0L }

    @Synchronized
    override fun setGroups(groups: List<RustFillGroup>, hasEveryRow: Boolean) {
        this.hasEveryRow = hasEveryRow
        val seen = HashSet<Pair<String, String>>()
        val now = ArrayList<Pair<RustFillGroupId, Entry>>()
        for (group in groups) {
            if (group.total == 0L || !seen.add(group.machineId to group.id.groupKey)) continue
            now += group.id to (entries[group.id]?.also { it.group = group } ?: Entry(group))
        }
        entries = now.sortedWith(compareBy({ it.first.hostId }, { it.first.nodeId }, { it.first.groupKey })).toMap(LinkedHashMap())
    }

    @Synchronized override fun restartHost(hostId: String) = restart { it.hostId == hostId }
    @Synchronized override fun restartMachine(hostId: String, nodeId: String?) = restart { it.hostId == hostId && it.nodeId == nodeId }

    private fun restart(isMeant: (RustFillGroupId) -> Boolean) {
        for ((id, entry) in entries.entries.toList()) if (isMeant(id)) entries[id] = Entry(entry.group)
    }

    @Synchronized
    override fun nextReads(): List<RustFillRead> = generateSequence { nextGroup() }.map { entry ->
        entry.state = RustFillState.READING
        entry.token = ++lastToken
        entry.isWanted = false
        val id = entry.group.id
        val page = JSONObject().put("kind", "group").put("groupKey", id.groupKey).put("filter", "all").put("limit", PAGE)
            .put("before", entry.before ?: JSONObject.NULL).apply { id.nodeId?.let { put("nodeId", it) } }
        RustFillRead(entry.token, id, page.toString())
    }.toList()

    private fun nextGroup(): Entry? {
        if (entries.values.count { it.state == RustFillState.READING } >= PARALLEL_READS) return null
        val readable = entries.values.filter { it.canRead }
        val taken = entries.values.sumOf { it.asked }
        // Reads run side by side, so what the other groups still need is kept free for them.
        val keptFree = entries.values.filter { !it.group.isOwnerMissing && (it.canRead || it.state == RustFillState.READING) }
            .sumOf { (it.group.total - it.asked).coerceAtLeast(0L) }
        return readable.minWithOrNull(place)?.takeIf { taken + (if (it.group.isOwnerMissing) keptFree else 0L) + it.nextPage <= LIMIT }
            ?: readable.filter { it.isWanted }.minWithOrNull(place)
    }

    @Synchronized
    override fun finishRead(token: Long, threadIds: List<String>, nextCursor: String?, oldestMs: Long?): RustFilledGroup? {
        val entry = reading(token) ?: return null
        // A cursor that does not move would ask for the same page for ever.
        if (nextCursor != null && (threadIds.isEmpty() || nextCursor == entry.before)) {
            entry.state = RustFillState.FAILED
            return null
        }
        entry.threadIds += threadIds
        entry.oldestMs = oldestMs ?: entry.oldestMs
        entry.before = nextCursor
        entry.state = if (nextCursor != null) RustFillState.OPEN else RustFillState.DONE
        return if (nextCursor != null) null else RustFilledGroup(entry.group.id, entry.threadIds.toList())
    }

    @Synchronized override fun failRead(token: Long) { reading(token)?.state = RustFillState.FAILED }

    private fun reading(token: Long) = entries.values.firstOrNull { it.state == RustFillState.READING && it.token == token }

    @Synchronized
    override fun loadMore(only: List<RustFillGroupId>) {
        if (only.isEmpty()) entries.values.filter { it.canRead }.minWithOrNull(place)?.isWanted = true
        else only.mapNotNull(entries::get).filter { it.canRead }.forEach { it.isWanted = true }
    }

    @Synchronized
    override fun retry() = entries.values.filter { it.state == RustFillState.FAILED }.forEach {
        it.state = RustFillState.OPEN
        it.isWanted = true
    }

    @Synchronized
    override fun status(): RustFillStatus {
        val isLoading = entries.values.any { it.state == RustFillState.READING } || nextGroup() != null
        return RustFillStatus(
            isComplete = hasEveryRow && entries.values.all { it.state == RustFillState.DONE && !it.group.isStale },
            isLoading = isLoading,
            hasFailed = entries.values.any { it.state == RustFillState.FAILED },
            canLoadMore = !isLoading && entries.values.any { it.canRead },
        )
    }

    @Synchronized override fun groupStates(): Map<RustFillGroupId, RustFillState> = entries.mapValues { it.value.state }

    private companion object {
        const val PAGE = 100L
        const val LIMIT = 500L
        const val PARALLEL_READS = 3
    }
}
