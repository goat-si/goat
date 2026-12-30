package si.goat.mobile.features.threads.launched

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.DirectThreadGroupsUniFfi
import si.goat.mobile.core.ffi.RustGroupCounts
import si.goat.mobile.core.ffi.RustGroupFilter
import si.goat.mobile.core.ffi.RustGroupSheetView
import si.goat.mobile.core.ffi.RustGroupSummaryPart
import si.goat.mobile.core.ffi.RustListItem
import si.goat.mobile.core.ffi.RustListSection
import si.goat.mobile.core.ffi.RustListStatus
import si.goat.mobile.core.ffi.RustListVariant
import si.goat.mobile.core.ffi.RustSheetThreadKey
import si.goat.mobile.core.ffi.ThreadGroupsFfi
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.list.LaunchedGroup
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.buildThreadRowEntry
import si.goat.mobile.features.threads.list.isThreadSettled
import si.goat.mobile.features.threads.list.isThreadSnoozed
import si.goat.mobile.features.threads.list.isThreadUnread
import si.goat.mobile.features.threads.list.resolveRawStatus

/** The thread list as it is now. A sheet takes the live threads of its coordinator from here. */
internal class ListedThreads(
    val groups: Map<String, LaunchedGroup>,
    val threads: Map<String, ThreadSummary>,
    val metadata: Map<String, ThreadListItemMetadata>,
    val hostCount: Int,
    val onlineHostIds: Set<String> = emptySet(),
    val offlineHostIds: Set<String> = emptySet(),
    val hasHostCatalog: Boolean = false,
)

/** A row of the sheet. [groupParts] is the line of the threads that this thread started itself. */
data class ThreadSheetRow(val entry: ThreadListV2Entry.ThreadRow, val metadata: ThreadListItemMetadata?, val groupParts: List<RustGroupSummaryPart>)

data class ThreadSheetState(
    val coordinatorId: String,
    val title: String,
    val parts: List<RustGroupSummaryPart> = emptyList(),
    val filter: RustGroupFilter = RustGroupFilter.ALL,
    val rows: List<ThreadSheetRow> = emptyList(),
    val hasMore: Boolean = false,
    val isLoading: Boolean = false,
    val loadFailed: Boolean = false,
    val hasUnread: Boolean = false,
    /** Why the last read did not work, in the words of the computer. */
    val readFailure: String? = null,
)

/** The row a thread has in a sheet, which is the row of the thread list. */
internal fun LaunchedThread.sheetRow(
    hostCount: Int,
    onlineHostIds: Set<String> = emptySet(),
    offlineHostIds: Set<String> = emptySet(),
    hasHostCatalog: Boolean = false,
): ThreadListV2Entry.ThreadRow {
    val isSnoozed = isThreadSnoozed(thread, metadata, System.currentTimeMillis())
    val isPinned = thread.isPinned && !isSnoozed
    return buildThreadRowEntry(
        thread = thread, meta = metadata,
        row = RustListItem.Row(
            threadId = thread.id,
            section = if (isSnoozed) RustListSection.SNOOZED else if (isPinned) RustListSection.PINNED else RustListSection.ACTIVE,
            variant = if (isSnoozed) RustListVariant.SLIM else RustListVariant.CARD,
            status = RustListStatus.valueOf(resolveRawStatus(thread, metadata).name),
            isSnoozed = isSnoozed, isPinned = isPinned, isSettled = isThreadSettled(thread, metadata), isUnread = isThreadUnread(thread, metadata),
            canMoveUp = false, canMoveDown = false, priorityRank = null,
        ),
        input = ThreadListV2Input(
            threads = emptyList(),
            hostCount = hostCount,
            onlineHostIds = onlineHostIds,
            offlineHostIds = offlineHostIds,
            hasHostCatalog = hasHostCatalog,
        ),
        searchMatch = null,
    )
}

/**
 * The threads behind the line of one coordinator while its sheet is open. The shared core orders, filters and pages them. This tells it what
 * the list shows, asks the computers for pages, and keeps the cards. Closing frees them.
 */
internal class ThreadSheetModel(
    private var group: LaunchedGroup,
    private var listed: ListedThreads,
    val client: LaunchedThreadsClient,
    private val scope: CoroutineScope,
    private val clockMs: () -> Long = System::currentTimeMillis,
    start: RustGroupFilter? = null,
    private val rules: ThreadGroupsFfi = DirectThreadGroupsUniFfi,
) {
    private val lock = Any()
    private val sheet = rules.groupSheet()
    @Volatile private var sources = client.groupSources(group.coordinator.id)
    private val known = HashMap<RustSheetThreadKey, LaunchedThread>()
    private var fromList = emptySet<RustSheetThreadKey>()

    /** Threads the person read here, with the sequence they saw. Newer news shows them as unread again. */
    private val readUpTo = HashMap<String, Long>()
    private var countsWhenRead: RustGroupCounts? = null
    private var readFailure: String? = null
    private var isClosed = false
    private var filter = start ?: group.counts.let { if (it.running + it.needsYou > 0L) RustGroupFilter.RUNNING else if (it.unread > 0L) RustGroupFilter.UNREAD else RustGroupFilter.ALL }
    private val _state = MutableStateFlow(ThreadSheetState(group.coordinator.id, group.coordinator.title, filter = filter))
    val state: StateFlow<ThreadSheetState> = _state

    init {
        // Without a list to ask, the host sent every thread already.
        if (sources.isEmpty()) sheet.beginLoad()?.let { sheet.finishLoad(it.token, emptyList(), null, 0) }
        show(listed)
    }

    /**
     * False when a computer has a list now that this sheet does not ask for, as after it connected. Then the sheet has to start again.
     * A list that is gone stays here, so asking for the rest of it fails and nothing looks complete.
     */
    fun hasAllSources(): Boolean {
        val now = client.groupSources(group.coordinator.id)
        if (now.any { new -> sources.none(new::isSameList) } || (now.isEmpty() && sources.any { it.isUnknown })) return false
        sources = sources.map { old -> now.firstOrNull(old::isSameList) ?: old }
        return true
    }

    fun show(now: ListedThreads) = update {
        listed = now
        val totalBefore = group.counts.total
        now.groups[group.coordinator.id]?.let { group = it }
        val live = group.childIds.mapNotNull { id ->
            now.threads[id]?.let { LaunchedThread(it, now.metadata[id], now.metadata[id]?.cardSequence ?: 0L) }
        }.associateBy { RustSheetThreadKey(it.thread.environmentId, it.thread.id) }
        // A thread that was deleted, archived or moved to another coordinator leaves the sheet too.
        for (key in fromList - live.keys) {
            // After a new connection a computer that counts its groups sends finished threads no more. It still counts them.
            if (group.counted.isNotEmpty() && group.counts.total >= totalBefore && key.threadId !in now.threads && known[key]?.isQuiet == true) continue
            sheet.remove(key)
            known.remove(key)
        }
        fromList = live.keys
        val changed = live.filter { (key, thread) -> known[key] != thread }
        known += changed
        if (changed.isNotEmpty()) sheet.upsert(changed.values.map { asRead(it).forSheet() })
    }

    fun select(next: RustGroupFilter) = update { filter = next }
    fun loadMore() { if (synchronized(lock) { startLoad() }) publish() }

    private inline fun update(change: () -> Unit) {
        synchronized(lock) { if (isClosed) return else change() }
        publish()
    }

    private fun counts(): RustGroupCounts = group.counts.let { if (it == countsWhenRead) it.copy(unread = 0L) else it }

    private fun asRead(thread: LaunchedThread): LaunchedThread = thread.readUpTo(readUpTo[thread.thread.id])

    private fun publish() {
        synchronized(lock) {
            if (isClosed) return
            if (isIncomplete(sheet.view(filter))) startLoad()
            val view = sheet.view(filter)
            val counts = counts()
            _state.value = ThreadSheetState(
                coordinatorId = group.coordinator.id, title = group.coordinator.title, parts = rules.groupSummary(false, counts), filter = filter,
                rows = view.threads.mapNotNull { key ->
                    known[key]?.let(::asRead)?.let {
                        ThreadSheetRow(
                            it.sheetRow(listed.hostCount, listed.onlineHostIds, listed.offlineHostIds, listed.hasHostCatalog),
                            it.metadata,
                            nested(it.thread),
                        )
                    }
                },
                hasMore = view.hasMore, isLoading = view.isLoading, loadFailed = view.loadFailed,
                hasUnread = counts.unread > 0L || known.values.any { asRead(it).isUnread }, readFailure = readFailure,
            )
        }
    }

    private fun nested(thread: ThreadSummary): List<RustGroupSummaryPart> =
        rules.groupSummary(false, (listed.groups[thread.id] ?: LaunchedGroup(thread, thread.ownCounts(), emptyList())).counts)

    /** A filtered list goes on by itself until it has what the line above it counts. All threads load their first page. */
    private fun isIncomplete(view: RustGroupSheetView): Boolean {
        val wanted = when (filter) {
            RustGroupFilter.RUNNING -> group.counts.running + group.counts.needsYou
            RustGroupFilter.UNREAD -> counts().unread
            RustGroupFilter.ALL -> minOf(group.counts.total, FIRST_PAGE)
        }
        return view.hasMore && !view.isLoading && !view.loadFailed && view.threads.size < wanted
    }

    /** One list after the other. The cursor the core keeps names the list and the place in it. */
    private fun startLoad(): Boolean {
        val load = if (isClosed) null else sheet.beginLoad()
        if (load == null) return false
        val index = load.cursor?.substringBefore(':')?.toIntOrNull() ?: 0
        val before = load.cursor?.substringAfter(':')?.ifEmpty { null }
        scope.launch {
            val page = (client.loadGroupPage(sources[index], before) as? CoreValueResult.Success)?.value
            synchronized(lock) {
                if (page == null) {
                    sheet.failLoad(load.token)
                    return@synchronized
                }
                val next = page.nextCursor?.let { "$index:$it" } ?: "${index + 1}:".takeIf { index < sources.lastIndex }
                val left = page.remaining + sources.drop(index + 1).sumOf { it.count }
                val isTaken = sheet.finishLoad(load.token, page.threads.map { asRead(it).forSheet() }, next, left)
                if (isTaken) for (thread in page.threads) {
                    val key = RustSheetThreadKey(thread.thread.environmentId, thread.thread.id)
                    if ((known[key]?.sequence ?: -1L) <= thread.sequence && key !in fromList) known[key] = thread
                }
            }
            publish()
        }
        return true
    }

    /** What is read is what the sheet shows at the tap. It looks read at once, and comes back when the computer refuses. */
    fun markAllRead() {
        val requests: List<ThreadReadRequest>
        val before: RustGroupCounts?
        synchronized(lock) {
            if (isClosed) return
            val unread = known.values.filter { asRead(it).isUnread }
            fun shown(threads: Collection<LaunchedThread>) = threads.associate { it.thread.id to it.sequence }
            requests = client.noteReads(ThreadReadPlan(shown(unread), mapOf(group.coordinator.id to GroupRead(group.counted, shown(known.values)))))
            before = countsWhenRead
            unread.forEach { readUpTo[it.thread.id] = it.sequence }
            countsWhenRead = group.counts
            readFailure = null
            sheet.upsert(unread.map { asRead(it).forSheet() })
        }
        publish()
        scope.launch {
            for (request in requests) {
                val result = request.send(clockMs())
                if (result == CoreActionResult.Accepted) continue
                val failed = request.failedIds(result).toSet()
                update {
                    failed.forEach(readUpTo::remove)
                    if (countsWhenRead == group.counts) countsWhenRead = before
                    readFailure = result.reason()
                    sheet.upsert(known.values.filter { it.thread.id in failed }.map { it.forSheet() })
                }
            }
        }
    }

    fun close() = synchronized(lock) {
        isClosed = true
        sheet.close()
        known.clear()
    }

    private companion object { const val FIRST_PAGE = 25L }
}

/** What the card of a thread says about the threads it started. */
internal fun ThreadSummary.ownCounts() = RustGroupCounts(childrenTotal.toLong(), childrenRunning.toLong(), childrenNeedsYou.toLong(), 0L)

internal fun CoreActionResult.reason(): String? = when (this) {
    CoreActionResult.Accepted -> null
    is CoreActionResult.QueuedOffline -> message
    is CoreActionResult.Unavailable -> reason
    is CoreActionResult.Rejected -> message
}
