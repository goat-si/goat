package si.goat.mobile.ui.features.thread

import si.goat.mobile.core.ThreadFeedRun
import si.goat.mobile.core.ThreadFeedRunStatus

/** RN `thread-feed/useThreadFeedSettleAnchor.ts:30-53`, `useThreadFeedRowActions.ts:31-74`. */
class ThreadFeedState {
    private val folds = mutableSetOf<String>()
    private val groups = mutableSetOf<String>()
    private val rows = mutableSetOf<String>()
    private var latest: ThreadFeedRun? = null
    fun isRunFoldExpanded(id: String) = id in folds
    fun isWorkGroupExpanded(id: String) = id in groups
    fun isWorkRowExpanded(id: String) = id in rows
    private fun toggle(values: MutableSet<String>, id: String) { if (!values.add(id)) values.remove(id) }
    fun toggleRunFold(id: String) = toggle(folds, id)
    fun toggleWorkGroup(id: String) = toggle(groups, id)
    fun toggleWorkRow(id: String, standInGroupId: String? = null) {
        toggle(rows, id)
        if (standInGroupId != null) {
            if (id in rows) groups.add(standInGroupId) else groups.remove(standInGroupId)
        }
    }
    fun observeLatestRun(run: ThreadFeedRun?) {
        val previous = latest
        latest = run
        if (previous == null || run == null) return
        if (previous.runId != run.runId) folds.remove(previous.runId)
        else if (previous.status == ThreadFeedRunStatus.RUNNING && run.status == ThreadFeedRunStatus.INTERRUPTED) folds.add(run.runId)
    }
}
