package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadRunBoundary

/** Builds the rows of the older feed only when something they are made of changed. */
internal class ThreadLegacyPresentationRows(private val isIncluded: Boolean) {
    private data class Key(
        val items: List<ThreadFeedItem>,
        val runBoundaries: List<ThreadRunBoundary>,
        val isStreaming: Boolean,
        val expandedRunFoldIds: Set<String>,
        val expandedWorkGroupIds: Set<String>,
        val expandedSubagentGroupIds: Set<String>,
        val expandedToolCallIds: Set<String>,
    )

    private var cachedKey: Key? = null
    private var cachedRows: List<ThreadFeedPresentationRow> = emptyList()
    private val groupNames = ThreadWorkGroupNames()
    var projectionCount: Int = 0
        private set

    fun project(
        items: List<ThreadFeedItem>, runBoundaries: List<ThreadRunBoundary>, isStreaming: Boolean, draft: ThreadDraftEntry,
    ): List<ThreadFeedPresentationRow> {
        if (!isIncluded) return emptyList()
        val key = Key(
            items, runBoundaries, isStreaming,
            draft.expandedRunFoldIds, draft.expandedWorkGroupIds, draft.expandedSubagentGroupIds, draft.expandedToolCallIds,
        )
        if (key == cachedKey) return cachedRows
        projectionCount += 1
        return buildThreadFeedPresentation(
            itemsNewestFirst = items,
            runBoundaries = runBoundaries,
            isStreaming = isStreaming,
            expandedRunFoldIds = draft.expandedRunFoldIds,
            expandedWorkGroupIds = draft.expandedWorkGroupIds,
            expandedSubagentGroupIds = draft.expandedSubagentGroupIds,
            expandedToolCallIds = draft.expandedToolCallIds,
            groupNames = groupNames,
        ).also {
            cachedKey = key
            cachedRows = it
        }
    }
}
