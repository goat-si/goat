package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.ThreadFeedRun
import si.goat.mobile.features.threads.ThreadFeedRunStatus

/** RN `thread-feed/useThreadFeedSettleAnchor.ts:30-53`, `useThreadFeedRowActions.ts:31-74`. */
class ThreadFeedState {
    private val folds = mutableSetOf<String>()
    private val groups = mutableSetOf<String>()
    private val openedRows = mutableSetOf<String>()
    private val groupNames = ThreadWorkGroupNames()
    private var cachedSource: si.goat.mobile.features.threads.ThreadFeedSource? = null
    private var cachedDisclosure: ThreadFeedDisclosure? = null
    private var cachedRows: List<ThreadFeedRow> = emptyList()
    var presentationCount: Int = 0
        private set
    private var latest: ThreadFeedRun? = null
    fun isRunFoldExpanded(id: String) = id in folds
    fun isWorkGroupExpanded(id: String) = id in groups
    fun isWorkRowExpanded(id: String) = id in openedRows
    private fun toggle(values: MutableSet<String>, id: String) { if (!values.add(id)) values.remove(id) }
    fun toggleRunFold(id: String) = toggle(folds, id)
    fun toggleWorkGroup(id: String) = toggle(groups, id)
    fun toggleWorkRow(id: String, standInGroupId: String? = null) {
        toggle(openedRows, id)
        if (standInGroupId != null) {
            if (id in openedRows) groups.add(standInGroupId) else groups.remove(standInGroupId)
        }
    }
    fun observeLatestRun(run: ThreadFeedRun?) {
        val previous = latest
        latest = run
        if (previous == null || run == null) return
        if (previous.runId != run.runId) folds.remove(previous.runId)
        else if (previous.status == ThreadFeedRunStatus.RUNNING && run.status == ThreadFeedRunStatus.INTERRUPTED) folds.add(run.runId)
    }

    fun rows(source: si.goat.mobile.features.threads.ThreadFeedSource): List<ThreadFeedRow> {
        val disclosure = ThreadFeedDisclosure(folds.toSet(), groups.toSet(), openedRows.toSet())
        if (source == cachedSource && disclosure == cachedDisclosure) return cachedRows
        cachedSource = source
        cachedDisclosure = disclosure
        presentationCount++
        cachedRows = ThreadFeedPresenter.rows(source, disclosure, groupNames)
        return cachedRows
    }
}
