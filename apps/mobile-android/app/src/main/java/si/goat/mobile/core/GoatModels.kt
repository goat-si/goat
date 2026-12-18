package si.goat.mobile.core

/**
 * Presentation-only models projected across the [GoatCoreClient] seam.
 *
 * Models containing standard Kotlin collections intentionally omit Compose `@Immutable`
 * annotations so strong-skipping stability checks remain truthful.
 */
sealed interface CoreConnectionState {
    /** Native M1-INT UniFFI core library is not yet linked into this build. */
    data class Unbound(val reason: String) : CoreConnectionState

    data object Disconnected : CoreConnectionState

    data class Connecting(val targetLabel: String) : CoreConnectionState

    data class Connected(
        val environmentId: String,
        val environmentName: String,
        val transportLabel: String,
    ) : CoreConnectionState

    data class Error(
        val message: String,
        val recoverable: Boolean = true,
    ) : CoreConnectionState
}

enum class BotRunStatus {
    ONLINE,
    RUNNING,
    NEEDS_ATTENTION,
    IDLE,
    OFFLINE,
}

data class BotSummary(
    val id: String,
    val name: String,
    val environmentName: String,
    val status: BotRunStatus,
    val statusDetail: String,
    val activeThreadCount: Int,
)

enum class PullRequestBadgeState {
    OPEN,
    MERGED,
    CLOSED,
}

data class ThreadSummary(
    val id: String,
    val title: String,
    val projectName: String,
    val environmentName: String,
    val updatedRelativeLabel: String,
    val unreadCount: Int = 0,
    val needsAttention: Boolean = false,
    val isRunning: Boolean = false,
    val pullRequestState: PullRequestBadgeState? = null,
    val pullRequestNumber: Int? = null,
)

enum class InboxItemKind {
    APPROVAL,
    DECISION,
    MENTION,
    FAILURE,
}

data class InboxItem(
    val id: String,
    val threadId: String,
    val title: String,
    val summary: String,
    val environmentName: String,
    val kind: InboxItemKind,
    val createdRelativeLabel: String,
    val requiresAction: Boolean,
)

enum class LibrarySectionId {
    NOTES,
    ARTIFACTS,
    PULL_REQUESTS,
    MEDIA_STUDIO,
    USAGE,
    ARCHIVE,
}

data class LibrarySectionSummary(
    val id: LibrarySectionId,
    val title: String,
    val subtitle: String,
    val itemCount: Int?,
)

data class WorkspaceSnapshot(
    val connectionState: CoreConnectionState,
    val activeEnvironmentName: String?,
    val accountInitial: String,
    val needsYouCount: Int,
    val bots: List<BotSummary>,
    val threads: List<ThreadSummary>,
    val inboxItems: List<InboxItem>,
    val librarySections: List<LibrarySectionSummary>,
)

enum class ThreadMessageKind(val wireName: String) {
    USER("user"),
    ASSISTANT("assistant"),
    TOOL("tool"),
    SYSTEM("system"),
}

data class ThreadFeedItem(
    val id: String,
    val kind: ThreadMessageKind,
    val authorLabel: String,
    val body: String,
    val timestampLabel: String,
    val isStreaming: Boolean = false,
) {
    /** Stable composite key for 120Hz LazyColumn reuse without ID collisions across item kinds. */
    val compositeKey: String get() = "${kind.wireName}:$id"
}

data class ThreadDetailSnapshot(
    val threadId: String,
    val title: String,
    val environmentName: String,
    val modelLabel: String,
    val isStreaming: Boolean,
    val items: List<ThreadFeedItem>,
)

sealed interface PairingState {
    data class Unbound(val reason: String) : PairingState

    data object Ready : PairingState

    data class Submitting(val sourceLabel: String) : PairingState

    data class Failed(val message: String) : PairingState

    data class Paired(val environmentName: String) : PairingState
}

sealed interface CoreActionResult {
    data object Accepted : CoreActionResult

    data class Unavailable(val reason: String) : CoreActionResult

    data class Rejected(val message: String) : CoreActionResult
}
