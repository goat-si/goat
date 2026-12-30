package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.ThreadFeedRun
import si.goat.mobile.features.threads.ThreadFeedRunStatus

/** RN `thread-feed/useThreadFeedSettleAnchor.ts:30-53`, `useThreadFeedRowActions.ts:31-74`. */
class ThreadFeedState {
    private val lock = Any()
    private val folds = mutableSetOf<String>()
    private val groups = mutableSetOf<String>()
    private val openedRows = mutableSetOf<String>()
    private val groupNames = ThreadWorkGroupNames()
    private var cachedSource: si.goat.mobile.features.threads.ThreadFeedSource? = null
    private var cachedDisclosure: ThreadFeedDisclosure? = null
    private var cachedRows: List<ThreadFeedRow> = emptyList()
    @Volatile
    var presentationCount: Int = 0
        private set
    @Volatile
    internal var lastProjectionThread: Thread? = null
        private set
    private var latest: ThreadFeedRun? = null
    fun isRunFoldExpanded(id: String): Boolean = synchronized(lock) { id in folds }
    fun isWorkGroupExpanded(id: String): Boolean = synchronized(lock) { id in groups }
    fun isWorkRowExpanded(id: String): Boolean = synchronized(lock) { id in openedRows }
    private fun toggleLocked(values: MutableSet<String>, id: String) { if (!values.add(id)) values.remove(id) }
    fun toggleRunFold(id: String) = synchronized(lock) { toggleLocked(folds, id) }
    fun toggleWorkGroup(id: String) = synchronized(lock) { toggleLocked(groups, id) }
    fun toggleWorkRow(id: String, standInGroupId: String? = null) = synchronized(lock) {
        toggleLocked(openedRows, id)
        if (standInGroupId != null) {
            if (id in openedRows) groups.add(standInGroupId) else groups.remove(standInGroupId)
        }
    }
    fun observeLatestRun(run: ThreadFeedRun?) = synchronized(lock) {
        val previous = latest
        latest = run
        if (previous == null || run == null) return@synchronized
        if (previous.runId != run.runId) folds.remove(previous.runId)
        else if (previous.status == ThreadFeedRunStatus.RUNNING && run.status == ThreadFeedRunStatus.INTERRUPTED) folds.add(run.runId)
    }

    fun rows(source: si.goat.mobile.features.threads.ThreadFeedSource): List<ThreadFeedRow> = synchronized(lock) {
        lastProjectionThread = Thread.currentThread()
        val disclosure = ThreadFeedDisclosure(folds.toSet(), groups.toSet(), openedRows.toSet())
        if (source == cachedSource && disclosure == cachedDisclosure) return@synchronized cachedRows
        cachedSource = source
        cachedDisclosure = disclosure
        presentationCount++
        cachedRows = ThreadFeedPresenter.rows(source, disclosure, groupNames)
        cachedRows
    }
}
