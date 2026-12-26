package si.goat.mobile.features.threads

import si.goat.mobile.features.threads.detail.CrossThreadCall

/** Feed item kinds from RN `apps/mobile/src/lib/threadActivity.ts:331-343`. */
enum class ThreadFeedItemKind {
    REASONING, COMMAND_EXECUTION, FILE_CHANGE, FILE_SEARCH, WEB_SEARCH, DYNAMIC_TOOL,
    SUBAGENT, APPROVAL_REQUEST, USER_INPUT_REQUEST, ERROR, NOTIFICATION, COMPACTION,
    HANDOFF, SYSTEM_NOTICE, PROPOSED_PLAN, THREAD_CREATED, FORK, HUMAN_HANDOFF,
    SECRET_REQUEST, RUN_INTERRUPT_RESULT, OTHER;

    val isToolLike: Boolean get() = this in setOf(
        REASONING, COMMAND_EXECUTION, FILE_CHANGE, FILE_SEARCH, WEB_SEARCH,
        APPROVAL_REQUEST, USER_INPUT_REQUEST, DYNAMIC_TOOL, SUBAGENT,
    )
}

enum class ThreadFeedLifecycle { IN_PROGRESS, COMPLETED, FAILED, DECLINED, STOPPED, IDLE }
enum class ThreadFeedToolAction {
    READ, LIST, EDIT, COMMAND, THREAD_CREATE, BROWSER, DEVICE, CODE_SEARCH, SEARCH, OTHER, UPDATE,
}
enum class ThreadFeedCommandActionType { READ, LIST, SEARCH, UNKNOWN }
data class ThreadFeedCommandAction(
    val type: ThreadFeedCommandActionType,
    val path: String? = null,
    val query: String? = null,
)
data class ThreadFeedLineCounts(val additions: Int, val deletions: Int)
enum class ThreadFeedSubagentStatus {
    PENDING, RUNNING, WAITING, COMPLETED, FAILED, IDLE, STOPPED;
    val isActive: Boolean get() = this == PENDING || this == RUNNING || this == WAITING
}

data class ThreadFeedSubagent(
    val id: String,
    val title: String,
    val status: ThreadFeedSubagentStatus,
    val statusLabel: String,
    val providerTurnId: String? = null,
    val childThreadId: String? = null,
    val providerId: String? = null,
    val modelLabel: String? = null,
    val detail: String? = null,
    val startedAt: Long? = null,
    val completedAt: Long? = null,
    val isProviderNative: Boolean = false,
    val remoteHost: String? = null,
)

/** Projected work item; RN `apps/mobile/src/lib/threadActivity.ts:568-602`. */
data class ThreadFeedActivity(
    val id: String,
    val createdAt: Long,
    val runId: String?,
    val attemptId: String? = null,
    val kind: ThreadFeedItemKind,
    val lifecycle: ThreadFeedLifecycle,
    val action: ThreadFeedToolAction = ThreadFeedToolAction.OTHER,
    val label: String,
    val liveLabel: String? = null,
    val callText: String? = null,
    val detail: String? = null,
    val exitCode: Int? = null,
    val changedFiles: List<String> = emptyList(),
    val lineCounts: ThreadFeedLineCounts? = null,
    val inlineDiff: String? = null,
    val patchOmitted: Boolean = false,
    val turnItemId: String? = null,
    val indicatesFailure: Boolean = false,
    val isProminentItem: Boolean = false,
    val isUsageLimit: Boolean = false,
    val questionAnswer: String? = null,
    /** How a question was closed that nobody answered. [label] is then the question. */
    val questionClosing: QuestionClosing? = null,
    val inlineAppItemId: String? = null,
    val inlineAppRevision: String? = null,
    val subagent: ThreadFeedSubagent? = null,
    val isStreaming: Boolean = false,
    val deferredWork: Boolean = false,
    val delegatedChildId: String? = null,
    val notifiedChildThreadId: String? = null,
    val commandActions: List<ThreadFeedCommandAction> = emptyList(),
    val crossThreadCall: CrossThreadCall? = null,
    val wasInterrupted: Boolean = false,
) {
    val isSevereProviderError get() = kind == ThreadFeedItemKind.ERROR && lifecycle == ThreadFeedLifecycle.FAILED
    /** The record of a question. It is never folded away. */
    val isQuestionRecord get() = questionAnswer != null || questionClosing != null
    val isProminent get() = isProminentItem || isSevereProviderError
    val outcome: ThreadFeedActivityOutcome? get() = when {
        kind == ThreadFeedItemKind.ERROR && lifecycle == ThreadFeedLifecycle.FAILED ->
            if (isUsageLimit) ThreadFeedActivityOutcome.NEUTRAL else ThreadFeedActivityOutcome.FAILURE
        kind == ThreadFeedItemKind.ERROR ->
            if (lifecycle == ThreadFeedLifecycle.COMPLETED) ThreadFeedActivityOutcome.SUCCESS
            else ThreadFeedActivityOutcome.NEUTRAL
        indicatesFailure -> ThreadFeedActivityOutcome.FAILURE
        kind == ThreadFeedItemKind.NOTIFICATION || !kind.isToolLike -> null
        lifecycle == ThreadFeedLifecycle.FAILED -> ThreadFeedActivityOutcome.FAILURE
        lifecycle == ThreadFeedLifecycle.COMPLETED -> ThreadFeedActivityOutcome.SUCCESS
        else -> ThreadFeedActivityOutcome.NEUTRAL
    }
    val resolvedTurnItemId: String get() =
        turnItemId?.takeIf { it.isNotBlank() } ?: id.removeSuffix(":diff").removeSuffix(":tool")
    val canExpand get() = !isSevereProviderError && notifiedChildThreadId == null &&
        (listOf(callText, detail, inlineDiff).any { !it.isNullOrBlank() } || questionAnswer != null || patchOmitted)
    val copyText get() = listOfNotNull(label, callText, detail).filter { it.isNotBlank() }.distinct().joinToString("\n")
}

enum class ThreadFeedActivityOutcome { SUCCESS, FAILURE, NEUTRAL }
enum class ThreadFeedInputIntent {
    NORMAL, STEER, PROMOTED_QUEUED_TO_STEER;

    val isSteer: Boolean get() = this == STEER || this == PROMOTED_QUEUED_TO_STEER
}
enum class ThreadFeedAnswerPhase { FINAL_ANSWER, COMMENTARY }
data class ThreadFeedCheckpoint(val runId: String, val fileCount: Int, val additions: Int, val deletions: Int)
data class ThreadFeedMessage(
    val item: ThreadFeedItem,
    val runId: String?,
    val intent: ThreadFeedInputIntent = ThreadFeedInputIntent.NORMAL,
    val phase: ThreadFeedAnswerPhase? = null,
    val createdAt: Long,
    val updatedAt: Long = createdAt,
    val checkpoint: ThreadFeedCheckpoint? = null,
    val lifecycle: ThreadFeedLifecycle = ThreadFeedLifecycle.COMPLETED,
    val isUnread: Boolean = false,
)
sealed interface ThreadFeedSourceEntry {
    data class Message(val message: ThreadFeedMessage) : ThreadFeedSourceEntry
    data class Activity(val activity: ThreadFeedActivity) : ThreadFeedSourceEntry
}
enum class ThreadFeedRunStatus {
    QUEUED, PREPARING, STARTING, RUNNING, WAITING, COMPLETED, FAILED, INTERRUPTED, CANCELLED,
}

/** RN `apps/mobile/src/lib/threadActivity.ts:638-649`. */
data class ThreadFeedRun(
    val runId: String,
    val status: ThreadFeedRunStatus,
    val startedAt: Long? = null,
    val completedAt: Long? = null,
    val turnEnded: Boolean = false,
) {
    val isUnsettled get() = status != ThreadFeedRunStatus.QUEUED &&
        (completedAt == null || status in setOf(
            ThreadFeedRunStatus.PREPARING, ThreadFeedRunStatus.STARTING,
            ThreadFeedRunStatus.RUNNING, ThreadFeedRunStatus.WAITING,
        ))
}
data class ThreadFeedSource(
    val entries: List<ThreadFeedSourceEntry>,
    val latestRun: ThreadFeedRun? = null,
    val activeWorkStartedAt: Long? = null,
    val runlessWorkActive: Boolean = false,
    val outbox: List<OutboxMessageItem> = emptyList(),
    val timingKnown: Boolean = true,
    val runBoundaries: List<ThreadRunBoundary> = emptyList(),
    /** The agent works, also when nobody said since when. */
    val isWorking: Boolean = activeWorkStartedAt != null,
)
