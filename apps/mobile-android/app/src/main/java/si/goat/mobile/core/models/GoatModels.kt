package si.goat.mobile.core.models

import si.goat.mobile.core.auth.ClientCacheSummary
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.features.bots.face.ThreadFaceFacts
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.launched.ExternalJobRef

/**
 * Core workspace presentation models projected across the [GoatCoreClient] seam.
 *
 * Models containing standard Kotlin collections intentionally omit Compose `@Immutable`
 * annotations so strong-skipping stability checks remain truthful.
 */
sealed interface CoreConnectionState {
    /** Native M1-INT UniFFI core library is not yet linked into this build. */
    data class Unbound(val reason: String) : CoreConnectionState

    data object Disconnected : CoreConnectionState

    data class Connecting(val targetLabel: String) : CoreConnectionState

    data class Reconnecting(
        val targetLabel: String,
        val attempt: Int = 1,
    ) : CoreConnectionState

    data class AuthExpired(
        val environmentName: String,
        val message: String,
    ) : CoreConnectionState

    data class Connected(
        val environmentId: String,
        val environmentName: String,
        val transportLabel: String,
        val routeKind: ConnectionRouteKind = ConnectionRouteKind.PEN_RELAY,
        val latencyMs: Int? = null,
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

enum class BotScheduleOutcome {
    SUCCESS,
    RUNNING,
    FAILED,
    PAUSED,
}

data class BotScheduleSummary(
    val id: String,
    val name: String,
    val cadenceLabel: String,
    val nextRunLabel: String,
    val lastOutcome: BotScheduleOutcome,
    val enabled: Boolean = true,
)

data class BotSummary(
    val id: String,
    val name: String,
    val environmentName: String,
    val status: BotRunStatus,
    val statusDetail: String,
    val activeThreadCount: Int,
    val isOwnedByMe: Boolean = true,
    val roleSummary: String = "",
    val defaultModelLabel: String = "Claude Sonnet 4",
    val schedules: List<BotScheduleSummary> = emptyList(),
    val rosterEnvironmentId: String? = null,
    val sessionThreadId: String? = null,
    val isMain: Boolean = false,
    val avatar: String = "",
    val avatarColor: String? = null,
    val avatarImageUrl: String? = null,
    val avatarCrop: String? = null,
    val defaultModelId: String? = null,
    val defaultProviderInstanceId: String? = null,
    val defaultReasoningEffort: String = "",
    /** The threads of the bot's further chats that are open. */
    val chatThreadIds: List<String> = emptyList(),
    val closedChatThreadIds: List<String> = emptyList(),
)

enum class PullRequestBadgeState {
    OPEN,
    DRAFT,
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
    /** The thread's current pull request link (RN resolveThreadCurrentPullRequestLink), what Ctrl+Shift+C copies first. */
    val pullRequestUrl: String? = null,
    val environmentId: String = "",
    val isPinned: Boolean = false,
    val isArchived: Boolean = false,
    val isOwnedByMe: Boolean = true,
    val botId: String? = null,
    val threadCwd: String? = null,
    val workspaceRoot: String? = null,
    val canOpenTerminal: Boolean = false,
    val lastMessagePreview: String = "",
    val updatedEpochMs: Long = 0L,
    /** When the card last changed, as its computer says. [updatedEpochMs] is the time of the last activity. Null for a card from this phone's cache. */
    val cardUpdatedAtMs: Long? = null,
    val activeRunStartedAtMs: Long? = null,
    val parentThreadId: String? = null,
    val parentEnvironmentId: String? = null,
    val childrenTotal: Int = 0,
    val childrenRunning: Int = 0,
    val childrenNeedsYou: Int = 0,
    val childrenFailed: Int = 0,
    val threadStatus: ThreadListStatus? = null,
    val workingDurationLabel: String? = null,
    val isSettled: Boolean = false,
    /** Nobody decided whether the thread is done. It stands on the Threads shelf while nothing goes on in it, and [isSettled] says nothing of that. */
    val restsWhenIdle: Boolean = false,
    val snoozedUntilEpochMs: Long? = null,
    val providerId: String? = null,
    /** The session of the Codex app this thread runs on, in lower case. A `codex://threads` link names it. */
    val codexSessionId: String? = null,
    /** The external job this thread works for, on the computer that sent the card. */
    val externalJob: ExternalJobRef? = null,
    /** What a bot's face reads from the card. Null for a card from this phone's cache. */
    val face: ThreadFaceFacts? = null,
    /**
     * When the thread last had a message or a run, as its card says. Only cards set it: [updatedEpochMs] also moves with a
     * rename in a replayed log. Null before the first message and when the card has no readable time.
     */
    val lastActivityAtMs: Long? = null,
    /** When a bot's chat was created. Null for other threads and when the card does not say. */
    val createdAtMs: Long? = null,
    /** Host reports auto-review active on this thread card; silent (`false`) by default (`PHIL-02`). */
    val autoReviewActive: Boolean = false,
    val titleSource: String? = null,
)

data class ThreadPageCursor(
    val nextCursor: String? = null,
    val hasMore: Boolean = false,
)

enum class InboxBucket(val label: String) {
    NEEDS_YOU("Needs You"),
    RUNNING("Running"),
    UNREAD_DONE("Unread Done"),
    SNOOZED("Snoozed"),
}

enum class InboxItemKind {
    APPROVAL,
    DECISION,
    QUESTION,
    MENTION,
    FAILURE,
    RUN_ACTIVE,
    RUN_DONE,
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
    val bucket: InboxBucket = if (requiresAction) InboxBucket.NEEDS_YOU else InboxBucket.UNREAD_DONE,
    val isRead: Boolean = false,
    val snoozedUntilLabel: String? = null,
    val questionPrompt: String? = null,
    val answerOptions: List<String> = emptyList(),
    val commandPreview: String? = null,
    val resolvedLabel: String? = null,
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
    val hosts: List<HostConnectionSummary> = emptyList(),
    val threadPagination: ThreadPageCursor = ThreadPageCursor(),
    val cacheSummary: ClientCacheSummary = ClientCacheSummary(),
    val isOffline: Boolean = false,
    val isLoading: Boolean = false,
    /** A connected computer has not sent its thread list yet, so an empty [threads] says nothing. */
    val awaitsThreads: Boolean = false,
    /** The paired computers, and whether each one has sent its thread list since the app started. */
    val hostAnswers: Map<String, Boolean> = emptyMap(),
)
