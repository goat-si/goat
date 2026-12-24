package si.goat.mobile.core.ffi

/**
 * The shared Inbox rules (`inbox_requests_ffi.rs`): one list out of the lists of every paired computer, the request behind a summary,
 * and one request from its summary to its answer. The names are those of the Rust enums.
 */
enum class InboxKind { APPROVAL, QUESTION, DECISION, RESEND, SIGNIN, SECRET, HANDOFF, UNSUPPORTED }

/** How far a listed request is from being answered. */
enum class InboxReadiness { READY, NEEDS_LOADING, OWNER_ONLY, UNSUPPORTED }

/** How far one request on screen is. */
enum class InboxPhase { NEEDS_LOADING, LOADING, READY, SUBMITTING, RESOLVED, STALE, UNREACHABLE, OWNER_ONLY, UNSUPPORTED }

enum class InboxAction {
    ACCEPT, ACCEPT_FOR_SESSION, ACCEPT_ALWAYS, DECLINE, CANCEL, ANSWER, DECIDE, RESEND, DROP, TAKE_OVER, SAVE, SAVE_LOGIN, SAVE_CARD, REFERENCE,
}

enum class InboxAnswerFailure { CLOSED, REFUSED, UNKNOWN }
enum class InboxRefusal { NOT_FOUND, AMBIGUOUS, OWNER_ONLY, NEEDS_LOADING, REQUEST_CHANGED, UNSUPPORTED }

internal data class InboxComputer(val environmentId: String, val nodeId: String?, val name: String?, val isConnected: Boolean)
internal data class InboxMachine(val nodeId: String, val name: String)
internal data class InboxFacts(
    val kind: InboxKind, val approvalDecisions: List<String> = emptyList(), val hasOptions: Boolean = false, val secretKind: String? = null,
)

/** One request, listed once. [environmentId] and [itemId] name the record to draw, [routeEnvironmentId] the computer that takes the answer. */
internal data class InboxRow(
    val key: String, val environmentId: String, val itemId: String, val ownerId: String, val threadId: String, val requestId: String?,
    val readiness: InboxReadiness, val revision: String, val facts: InboxFacts, val routedToParent: Boolean,
    val routeEnvironmentId: String, val routeMachine: InboxMachine?, val isConnected: Boolean,
)

/** What a card, a notification or a link knows about a request. The thread id has no environment in front. */
internal data class InboxRef(val environmentId: String? = null, val threadId: String? = null, val itemId: String? = null, val requestId: String? = null)

internal sealed interface InboxRoute {
    data class To(val environmentId: String, val machine: InboxMachine?, val threadId: String, val requestId: String) : InboxRoute
    data class Refused(val why: InboxRefusal) : InboxRoute
}

/** An open request of a thread. [openedJson] is its line in the log, [itemJson] the approval or question it is about. */
internal data class InboxOpenRequest(
    val requestId: String, val facts: InboxFacts, val texts: List<String>, val readiness: InboxReadiness, val openedJson: String, val itemJson: String?,
)

internal data class InboxCommand(val command: String, val outcome: String?, val answerType: String?, val keepsOpen: Boolean)

internal sealed interface InboxEvent {
    data class Listed(val requestId: String?, val readiness: InboxReadiness, val revision: String) : InboxEvent
    data object Unlisted : InboxEvent
    data object Load : InboxEvent
    data class Loaded(val requestId: String, val readiness: InboxReadiness) : InboxEvent
    data object LoadedNothing : InboxEvent
    data object LoadFailed : InboxEvent
    data class Submit(val requestId: String) : InboxEvent
    data class Accepted(val keepsOpen: Boolean) : InboxEvent
    data class Reopened(val requestId: String) : InboxEvent
    data class Failed(val failure: InboxAnswerFailure) : InboxEvent
}

/** The state of one request. It never changes itself: [on] gives the next one, or null when the event does not fit. */
internal interface InboxRequestTrack {
    val phase: InboxPhase
    val requestId: String?
    val isListed: Boolean
    val answeredRequestIds: List<String>
    val isUnconfirmed: Boolean
    fun on(event: InboxEvent): InboxRequestTrack?
}

internal interface InboxFleet {
    fun setComputers(computers: List<InboxComputer>)

    /** False when the list cannot be read. The last one stays then. */
    fun applyList(environmentId: String, itemsJson: String): Boolean
    fun removeComputer(environmentId: String)
    fun rows(): List<InboxRow>
    fun find(wanted: InboxRef): InboxRow?

    /** [loadedRequestId] is the request on screen that was read from the thread, or null for an answer from the list. */
    fun answerTarget(wanted: InboxRef, loadedRequestId: String?): InboxRoute
}

/** `DirectInboxUniFfi` calls the Rust library. The JVM tests, which have none, bring their own. */
internal interface InboxCore {
    fun fleet(): InboxFleet
    fun track(): InboxRequestTrack
    fun openRequests(linesJson: String): List<InboxOpenRequest>
    fun matchRequest(
        requestId: String?, kind: InboxKind, words: List<String>, open: List<InboxOpenRequest>, keeping: String?, answered: List<String>,
    ): String?
    fun availableActions(facts: InboxFacts, phase: InboxPhase, canOperate: Boolean): List<InboxAction>
    fun command(kind: InboxKind, action: InboxAction): InboxCommand?
    fun answerFailure(reason: String?): InboxAnswerFailure
}
