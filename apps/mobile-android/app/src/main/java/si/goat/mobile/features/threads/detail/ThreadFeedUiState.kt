package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.ApprovalPresentation
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.PendingUserInput
import si.goat.mobile.features.threads.ThreadFeedRunStatus

/** What the feed and the pending cards draw (RN `ThreadFeed.tsx`, `ThreadDetailScreen.tsx:1785-1860`). */
data class ThreadFeedUiState(
    val rows: List<ThreadFeedRow> = emptyList(),
    /** The tool-call setting leaves something of this thread out. */
    val hidesRows: Boolean = false,
    val hasMoreHistory: Boolean = false,
    val presentation: ThreadContentPresentation = ThreadContentPresentation.Loading(),
    val canOperateThread: Boolean = true,
    val approval: PendingApproval? = null,
    val approvalPresentation: ApprovalPresentation? = null,
    val approvalIndex: Int = 0,
    val approvalCount: Int = 0,
    val approvalClosed: Boolean = false,
    val question: PendingUserInput? = null,
    val questionIndex: Int = 0,
    val questionCount: Int = 0,
    val questionCollapsed: Boolean = false,
    val questionAnswers: Map<String, List<String>>? = null,
    val secretRequest: ThreadPendingSecretRequest? = null,
    val secretIndex: Int = 0,
    val secretCount: Int = 0,
    val handoffRequest: ThreadPendingHandoffRequest? = null,
    val handoffIndex: Int = 0,
    val handoffCount: Int = 0,
    val pendingResend: ThreadPendingResendRequest? = null,
    val pendingResendCount: Int = 0,
    val usageLimitRecovery: ThreadUsageLimitRecoveryModel? = null,
    val worktreeSetup: WorktreeSetupSnapshot? = null,
    val heldTurnId: String? = null,
    val checkpointTurnByRunId: Map<String, Int> = emptyMap(),
    val latestCheckpointTurn: Int? = null,
    val latestRunStatus: ThreadFeedRunStatus? = null,
    val isOffline: Boolean = false,
    val respondingRequestId: String? = null,
    val draftRevision: Long = 0,
    val errorMessage: String? = null,
    val olderHistory: ThreadOlderHistory = ThreadOlderHistory.IDLE,
    /** How many loads of earlier pages are over. */
    val olderLoads: Int = 0,
    /** Where the loaded part begins, see [historyStart]. */
    val historyStart: String = "",
)
