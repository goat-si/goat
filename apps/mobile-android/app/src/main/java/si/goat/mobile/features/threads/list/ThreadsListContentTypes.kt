package si.goat.mobile.features.threads.list

/**
 * Explicit Compose `LazyColumn` slot content types so `CARD` and `SLIM` thread rows never thrash
 * subcomposition slots across shelf boundaries and `items(...)` never touches Kotlin reflection.
 */
internal enum class ThreadsListItemContentType {
    FEEDBACK,
    PENDING_DRAFTS,
    DECISIONS,
    THREAD_GROUPS,
    BOTS_FOLD_HEADER,
    BOTS_FOLD_ROW,
    PINNED_HEADER,
    PRIORITY_HEADER,
    THREADS_DIVIDER,
    PENDING_ROW,
    THREAD_ROW_CARD,
    THREAD_ROW_SLIM,
    LAUNCH_GROUP_ROW,
    JOB_ROW,
    SHELF_HEADER,
    PROJECT_HEADER,
    PAST_JOBS_ROW,
    PAGING_FOOTER,
    EMPTY_MESSAGE,
}

internal fun threadListV2ContentType(entry: ThreadListV2Entry): ThreadsListItemContentType = when (entry) {
    is ThreadListV2Entry.BotsFoldHeader -> ThreadsListItemContentType.BOTS_FOLD_HEADER
    is ThreadListV2Entry.BotsFoldRow -> ThreadsListItemContentType.BOTS_FOLD_ROW
    is ThreadListV2Entry.PinnedHeader -> ThreadsListItemContentType.PINNED_HEADER
    is ThreadListV2Entry.PriorityHeader -> ThreadsListItemContentType.PRIORITY_HEADER
    is ThreadListV2Entry.ThreadsDivider -> ThreadsListItemContentType.THREADS_DIVIDER
    is ThreadListV2Entry.PendingRow -> ThreadsListItemContentType.PENDING_ROW
    is ThreadListV2Entry.ThreadRow -> when (entry.variant) {
        ThreadListV2RowVariant.CARD -> ThreadsListItemContentType.THREAD_ROW_CARD
        ThreadListV2RowVariant.SLIM -> ThreadsListItemContentType.THREAD_ROW_SLIM
    }
    is ThreadListV2Entry.LaunchGroupRow -> ThreadsListItemContentType.LAUNCH_GROUP_ROW
    is ThreadListV2Entry.JobRow -> ThreadsListItemContentType.JOB_ROW
    is ThreadListV2Entry.ShelfHeader -> ThreadsListItemContentType.SHELF_HEADER
    is ThreadListV2Entry.ProjectHeader -> ThreadsListItemContentType.PROJECT_HEADER
    is ThreadListV2Entry.ProjectMoreRow -> ThreadsListItemContentType.PAGING_FOOTER
    is ThreadListV2Entry.PastJobsRow -> ThreadsListItemContentType.PAST_JOBS_ROW
}
