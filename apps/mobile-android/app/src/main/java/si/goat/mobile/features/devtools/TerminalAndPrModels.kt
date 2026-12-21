package si.goat.mobile.features.devtools

// Terminal Models (1:1 mirror of iOS GoatCoreTerminalAndPrModels.swift & Rust M1-H1 terminal)

enum class TerminalStatus(val label: String) {
    STARTING("Starting"),
    RUNNING("Running"),
    RECONNECTING("Reconnecting"),
    EXITED("Exited"),
    CLOSED("Closed"),
    ERROR("Disconnected"),
    ;

    val isInteractive: Boolean
        get() = this == RUNNING || this == STARTING
}

data class TerminalDimensions(
    val cols: Int = 80,
    val rows: Int = 24,
)

data class TerminalCursor(
    val epoch: Long = 1L,
    val byteOffset: Long = 0L,
)

data class TerminalMetadata(
    val title: String,
    val scrollbackLines: Int,
    val scrollbackLimit: Int = 500,
    val altScreen: Boolean = false,
    val bellCount: Long = 0L,
    val lastOutputAtMs: Long? = null,
)

data class TerminalOutputLine(
    val id: String,
    val text: String,
)

data class TerminalSessionItem(
    val sessionId: String,
    val environmentId: String,
    val threadId: String,
    val cwd: String,
    val status: TerminalStatus,
    val exitCode: Int? = null,
    val dimensions: TerminalDimensions = TerminalDimensions(),
    val metadata: TerminalMetadata,
    val reconnectGeneration: Long = 1L,
    val cursor: TerminalCursor = TerminalCursor(),
    val outputLines: List<TerminalOutputLine> = emptyList(),
    val worktreePath: String? = null,
)

data class TerminalSnapshot(
    val revision: Long,
    val activeSessionId: String?,
    val resizeDebounceMs: Long = 150L,
    val sessions: List<TerminalSessionItem>,
)

// Pull Requests Models (1:1 mirror of iOS GoatCoreTerminalAndPrModels.swift & Rust M1-H1 prs_types)

enum class PrState(val label: String) {
    OPEN("Open"),
    DRAFT("Draft"),
    MERGED("Merged"),
    CLOSED("Closed"),
}

enum class PrMergeableState(val label: String) {
    MERGEABLE("Ready to merge"),
    CONFLICTING("Has conflicts"),
    BEHIND("Behind base"),
    BLOCKED("Merge blocked"),
    UNKNOWN("Checking mergeability"),
}

enum class PrCheckStatus {
    QUEUED,
    IN_PROGRESS,
    COMPLETED,
}

enum class PrCheckConclusion(val label: String) {
    SUCCESS("Success"),
    FAILURE("Failure"),
    NEUTRAL("Neutral"),
    CANCELLED("Cancelled"),
    TIMED_OUT("Timed out"),
    SKIPPED("Skipped"),
    ACTION_REQUIRED("Action required"),
    PENDING("Pending"),
}

enum class PrCheckRollupState(val label: String) {
    EMPTY("No checks"),
    PASSING("Checks passing"),
    PENDING("Checks running"),
    FAILING("Checks failing"),
    CANCELLED("Checks cancelled"),
}

enum class PrReviewEvent(val label: String) {
    COMMENT("Commented"),
    APPROVE("Approved"),
    REQUEST_CHANGES("Changes requested"),
}

data class PrCheckRunItem(
    val checkId: String,
    val name: String,
    val status: PrCheckStatus,
    val conclusion: PrCheckConclusion,
    val detailsUrl: String? = null,
    val updatedAtMs: Long? = null,
)

data class PrCheckRollupItem(
    val state: PrCheckRollupState,
    val total: Int,
    val passed: Int,
    val failed: Int,
    val pending: Int,
    val skipped: Int = 0,
    val neutral: Int = 0,
    val cancelled: Int = 0,
)

data class PrReviewCommentItem(
    val commentId: String,
    val author: String,
    val body: String,
    val path: String? = null,
    val line: Int? = null,
    val resolved: Boolean = false,
    val createdAtMs: Long = 0L,
    val event: PrReviewEvent? = null,
)

data class PrSummaryItem(
    val prId: String,
    val repo: String,
    val number: Long,
    val title: String,
    val author: String,
    val state: PrState,
    val mergeable: PrMergeableState,
    val headRef: String,
    val baseRef: String,
    val headSha: String,
    val observedSeq: Long = 1L,
    val watched: Boolean = false,
    val checkRollup: PrCheckRollupItem,
    val commentCount: Int = 0,
    val unresolvedCommentCount: Int = 0,
    val changedFilesCount: Int = 0,
    val additions: Int = 0,
    val deletions: Int = 0,
    val updatedAtMs: Long = 0L,
)

data class PrDetailItem(
    val summary: PrSummaryItem,
    val body: String,
    val url: String? = null,
    val checks: List<PrCheckRunItem> = emptyList(),
    val reviewComments: List<PrReviewCommentItem> = emptyList(),
)

data class PrFilter(
    val state: PrState? = null,
    val repo: String? = null,
    val watchedOnly: Boolean = false,
    val searchQuery: String? = null,
)

data class PrSnapshot(
    val revision: Long,
    val filter: PrFilter,
    val totalCount: Int,
    val watchedCount: Int,
    val items: List<PrSummaryItem>,
)

enum class PrMergeMethod(val label: String) {
    SQUASH("Squash"),
    MERGE("Merge"),
    REBASE("Rebase"),
}

sealed interface PrActionKind {
    val expectedHeadSha: String

    data class Merge(
        val method: PrMergeMethod,
        override val expectedHeadSha: String,
    ) : PrActionKind

    data class Approve(
        override val expectedHeadSha: String,
    ) : PrActionKind

    data class RequestChanges(
        val body: String,
        override val expectedHeadSha: String,
    ) : PrActionKind

    data class Close(
        override val expectedHeadSha: String,
    ) : PrActionKind

    data class Reopen(
        override val expectedHeadSha: String,
    ) : PrActionKind
}

/** Explicit value-or-error envelope for M4-A async developer surface reads/mutations. */
sealed interface CoreValueResult<out T> {
    data class Success<T>(val value: T) : CoreValueResult<T>
    data class Failure(
        val message: String,
        val isUnavailable: Boolean = false,
        val errorCode: String? = null,
    ) : CoreValueResult<Nothing>
}
