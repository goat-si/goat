package si.goat.mobile.ui.features.thread

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.ComposerModelOption
import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.core.ComposerSuggestion
import si.goat.mobile.core.InlineApprovalPayload
import si.goat.mobile.core.OutboxMessageItem
import si.goat.mobile.core.SuggestionTrigger
import si.goat.mobile.core.ThreadDetailSnapshot
import si.goat.mobile.core.ThreadFeedItem
import si.goat.mobile.core.ThreadRunBoundary
import si.goat.mobile.features.agentawareness.SubagentPillSegment
import si.goat.mobile.features.composerattach.QuestionAttachmentKey
import java.util.concurrent.atomic.AtomicLong

sealed interface MarkdownBlock {
    data class Heading(val text: String, val level: Int = 2) : MarkdownBlock
    data class Bullet(val text: String) : MarkdownBlock
    data class CodeBlock(val language: String?, val code: String) : MarkdownBlock
    data class Paragraph(val text: String) : MarkdownBlock
}

sealed interface ThreadFeedLoadState {
    data object Loading : ThreadFeedLoadState
    data object Ready : ThreadFeedLoadState
    data class Error(val message: String) : ThreadFeedLoadState
}

sealed interface ApprovalBiometricOutcome {
    data object Authorized : ApprovalBiometricOutcome
    data object Cancelled : ApprovalBiometricOutcome
    data class Denied(val reason: String) : ApprovalBiometricOutcome
    data class Unavailable(val reason: String) : ApprovalBiometricOutcome
}

fun interface ThreadApprovalBiometricGate {
    suspend fun authorize(approval: InlineApprovalPayload): ApprovalBiometricOutcome
}

/**
 * Default fail-closed biometric gate for protected inline approvals: never silently bypasses
 * authentication when a live BiometricPrompt bridge is absent.
 */
class FailClosedThreadApprovalBiometricGate(
    private val reason: String = "Biometric verification is required for protected approvals.",
) : ThreadApprovalBiometricGate {
    override suspend fun authorize(approval: InlineApprovalPayload): ApprovalBiometricOutcome =
        ApprovalBiometricOutcome.Unavailable(reason)
}

private val PROTECTED_APPROVAL_RISK_KEYWORDS = listOf(
    "biometric",
    "high",
    "critical",
    "destructive",
    "production",
    "deploy",
    "secret",
    "privilege",
    "protected",
)

internal fun approvalRequiresBiometric(approval: InlineApprovalPayload): Boolean {
    val normalized = approval.riskLabel.trim().lowercase()
    return PROTECTED_APPROVAL_RISK_KEYWORDS.any { keyword -> keyword in normalized }
}

internal enum class ThreadActionKind {
    APPROVAL,
    ASK,
}

internal data class ThreadActionKey(
    val kind: ThreadActionKind,
    val actionId: String,
)

/**
 * Lifecycle-scoped, fail-closed bridge exposing live per-action submitting/error/retry state from
 * an active [ThreadViewModel] to [ThreadFeedRow] when callers such as the M3-INT-owned
 * `ThreadDetailScreen` do not yet pass explicit action-state arguments.
 *
 * Keyed by `(kind, actionId)` with per-owner entries:
 * - Multiple concurrent ViewModels sharing the same `(kind, actionId)` fail closed (`observe`
 *   returns `null`) rather than routing Retry to another client/ViewModel.
 * - Disposing one ViewModel removes only its own entries, leaving other active ViewModels intact.
 */
internal data class ThreadActionLiveState(
    val isSubmitting: Boolean = false,
    val errorMessage: String? = null,
    val onRetry: (() -> Unit)? = null,
)

internal class ThreadActionBridgeHandle(
    val ownerToken: Any,
    val stateFlow: StateFlow<ThreadActionLiveState>,
)

internal object ThreadActionBridge {
    private val lock = Any()
    private val active = HashMap<ThreadActionKey, MutableList<ThreadActionBridgeHandle>>()

    fun register(
        kind: ThreadActionKind,
        actionId: String,
        ownerToken: Any,
        stateFlow: StateFlow<ThreadActionLiveState>,
    ) = synchronized(lock) {
        val key = ThreadActionKey(kind, actionId)
        val handles = active.getOrPut(key) { mutableListOf() }
        val existingIndex = handles.indexOfFirst { it.ownerToken === ownerToken }
        val handle = ThreadActionBridgeHandle(ownerToken = ownerToken, stateFlow = stateFlow)
        if (existingIndex >= 0) {
            handles[existingIndex] = handle
        } else {
            handles.add(handle)
        }
    }

    /**
     * Returns the live state flow ONLY when exactly one active owner is registered for
     * `(kind, actionId)`. Fails closed (`null`) if zero or multiple owners share the ID.
     */
    fun observe(kind: ThreadActionKind, actionId: String): StateFlow<ThreadActionLiveState>? =
        synchronized(lock) {
            val handles = active[ThreadActionKey(kind, actionId)] ?: return@synchronized null
            if (handles.size == 1) handles[0].stateFlow else null
        }

    fun unregisterKeys(ownerToken: Any, keepKeys: Set<ThreadActionKey>) = synchronized(lock) {
        val iterator = active.entries.iterator()
        while (iterator.hasNext()) {
            val (key, handles) = iterator.next()
            if (key !in keepKeys) {
                handles.removeAll { it.ownerToken === ownerToken }
                if (handles.isEmpty()) iterator.remove()
            }
        }
    }

    fun unregisterAll(ownerToken: Any) = synchronized(lock) {
        val iterator = active.entries.iterator()
        while (iterator.hasNext()) {
            val (_, handles) = iterator.next()
            handles.removeAll { it.ownerToken === ownerToken }
            if (handles.isEmpty()) iterator.remove()
        }
    }
}

internal data class ThreadActionReservation(
    val actionId: String,
    val token: Long,
)

data class PendingAskRetry(
    val answer: String,
    val fromDraft: Boolean,
    val draftRevision: Long,
    val attachments: List<ComposerAttachment> = emptyList(),
    /** The question card that submitted; its attachments alone travel with the answer. */
    val questionId: String? = null,
)

internal data class ThreadAskSubmissionReservation(
    val askId: String,
    val token: Long,
    val answer: String,
    val fromDraft: Boolean,
    val draftRevision: Long,
    val attachments: List<ComposerAttachment> = emptyList(),
    val questionKey: QuestionAttachmentKey = QuestionAttachmentKey(askId = askId, questionId = askId),
)

data class ActiveTriggerQuery(
    val trigger: SuggestionTrigger,
    val startIndex: Int,
    val query: String,
)

data class ThreadDraftEntry(
    val draftText: String = "",
    val attachments: List<ComposerAttachment> = emptyList(),
    val draftRevision: Long = 0L,
    val isSending: Boolean = false,
    val sendReservationToken: Long = 0L,
    val nextAttachmentSeq: Int = 1,
    val expandedToolCallIds: Set<String> = emptySet(),
    val expandedRunFoldIds: Set<String> = emptySet(),
    val expandedWorkGroupIds: Set<String> = emptySet(),
    val expandedSubagentGroupIds: Set<String> = emptySet(),
    val draftAskAnswers: Map<String, String> = emptyMap(),
    val draftQuestionAttachments: Map<QuestionAttachmentKey, List<ComposerAttachment>> = emptyMap(),
    val draftAskRevisions: Map<String, Long> = emptyMap(),
    val inFlightActionTokens: Map<String, Long> = emptyMap(),
    val actionErrors: Map<String, String> = emptyMap(),
    val lastApprovalDecisions: Map<String, Boolean> = emptyMap(),
    val lastAskSubmissions: Map<String, PendingAskRetry> = emptyMap(),
) {
    val inFlightActionIds: Set<String>
        get() = inFlightActionTokens.keys

    val isIdleAndEmpty: Boolean
        get() = !isSending &&
            draftText.isEmpty() &&
            attachments.isEmpty() &&
            expandedToolCallIds.isEmpty() &&
            expandedRunFoldIds.isEmpty() &&
            expandedWorkGroupIds.isEmpty() &&
            expandedSubagentGroupIds.isEmpty() &&
            draftAskAnswers.isEmpty() &&
            draftQuestionAttachments.isEmpty() &&
            inFlightActionTokens.isEmpty() &&
            actionErrors.isEmpty() &&
            lastApprovalDecisions.isEmpty() &&
            lastAskSubmissions.isEmpty()
}

data class ThreadSendReservation(
    val revision: Long,
    val draftText: String,
    val attachments: List<ComposerAttachment>,
    val token: Long = 0L,
)

/**
 * Shared per-thread draft & in-flight action/send coordinator backed by a bounded LRU map.
 *
 * Every reservation carries a unique monotonic token so cancellation cleanup and completion
 * handlers are strictly idempotent and can never release a newer reservation.
 */
class ThreadDraftStore(
    private val maxEntries: Int = 32,
) {
    private val lock = Any()
    private val nextReservationToken = AtomicLong(0L)
    private val flows = LinkedHashMap<String, MutableStateFlow<ThreadDraftEntry>>(16, 0.75f, true)

    fun observe(threadId: String): StateFlow<ThreadDraftEntry> = synchronized(lock) {
        getOrCreateLocked(threadId).asStateFlow()
    }

    fun get(threadId: String): ThreadDraftEntry = synchronized(lock) {
        flows[threadId]?.value ?: ThreadDraftEntry()
    }

    fun put(threadId: String, entry: ThreadDraftEntry) = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        flow.value = entry
        pruneLocked(keepThreadId = threadId)
    }

    fun mutate(threadId: String, transform: (ThreadDraftEntry) -> ThreadDraftEntry): ThreadDraftEntry =
        synchronized(lock) {
            val flow = getOrCreateLocked(threadId)
            val next = transform(flow.value)
            flow.value = next
            pruneLocked(keepThreadId = threadId)
            next
        }

    fun tryReserveSend(threadId: String): ThreadSendReservation? = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        if (current.isSending) return null
        val token = nextReservationToken.incrementAndGet()
        val reservation = ThreadSendReservation(
            revision = current.draftRevision,
            draftText = current.draftText,
            attachments = current.attachments,
            token = token,
        )
        flow.value = current.copy(isSending = true, sendReservationToken = token)
        reservation
    }

    fun finishSend(
        threadId: String,
        reservation: ThreadSendReservation,
        clearDraftIfUnchanged: Boolean,
    ) = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        if (!current.isSending) return@synchronized
        if (reservation.token != 0L && current.sendReservationToken != reservation.token) {
            return@synchronized
        }
        val shouldClear = clearDraftIfUnchanged && current.draftRevision == reservation.revision
        flow.value = if (shouldClear) {
            current.copy(
                draftText = "",
                attachments = emptyList(),
                draftRevision = current.draftRevision + 1L,
                isSending = false,
                sendReservationToken = 0L,
            )
        } else {
            current.copy(isSending = false, sendReservationToken = 0L)
        }
        pruneLocked(keepThreadId = threadId)
    }

    internal fun tryReserveAction(threadId: String, actionId: String): ThreadActionReservation? =
        synchronized(lock) {
            val flow = getOrCreateLocked(threadId)
            val current = flow.value
            if (actionId in current.inFlightActionTokens) return null
            val token = nextReservationToken.incrementAndGet()
            flow.value = current.copy(
                inFlightActionTokens = current.inFlightActionTokens + (actionId to token),
                actionErrors = current.actionErrors - actionId,
            )
            ThreadActionReservation(actionId = actionId, token = token)
        }

    internal fun tryReserveApproval(
        threadId: String,
        approvalId: String,
        approve: Boolean,
    ): ThreadActionReservation? = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        if (approvalId in current.inFlightActionTokens) return null
        val token = nextReservationToken.incrementAndGet()
        flow.value = current.copy(
            inFlightActionTokens = current.inFlightActionTokens + (approvalId to token),
            actionErrors = current.actionErrors - approvalId,
            lastApprovalDecisions = current.lastApprovalDecisions + (approvalId to approve),
        )
        ThreadActionReservation(actionId = approvalId, token = token)
    }

    internal fun tryReserveAskSubmission(
        threadId: String,
        askId: String,
        explicitAnswer: String?,
        questionId: String = askId,
    ): ThreadAskSubmissionReservation? = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        if (askId in current.inFlightActionTokens) return null
        val fromDraft = explicitAnswer == null
        val answer = (explicitAnswer ?: current.draftAskAnswers[askId].orEmpty()).trim()
        val questionKey = QuestionAttachmentKey(askId = askId, questionId = questionId)
        val askAttachments = current.draftQuestionAttachments[questionKey].orEmpty()
        if (answer.isEmpty() && askAttachments.isEmpty()) return null
        val revision = current.draftAskRevisions[askId] ?: 0L
        val token = nextReservationToken.incrementAndGet()
        flow.value = current.copy(
            inFlightActionTokens = current.inFlightActionTokens + (askId to token),
            actionErrors = current.actionErrors - askId,
            lastAskSubmissions = current.lastAskSubmissions + (
                askId to PendingAskRetry(
                    answer = answer,
                    fromDraft = fromDraft,
                    draftRevision = revision,
                    attachments = askAttachments,
                    questionId = questionId,
                )
            ),
        )
        ThreadAskSubmissionReservation(
            askId = askId,
            token = token,
            answer = answer,
            fromDraft = fromDraft,
            draftRevision = revision,
            attachments = askAttachments,
            questionKey = questionKey,
        )
    }

    internal fun finishAskSubmission(
        threadId: String,
        reservation: ThreadAskSubmissionReservation,
        accepted: Boolean,
        errorMessage: String? = null,
    ) = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        if (current.inFlightActionTokens[reservation.askId] != reservation.token) return@synchronized
        val currentRevision = current.draftAskRevisions[reservation.askId] ?: 0L
        val shouldClearDraft = accepted && reservation.fromDraft && currentRevision == reservation.draftRevision
        val nextDrafts = if (shouldClearDraft) {
            current.draftAskAnswers - reservation.askId
        } else {
            current.draftAskAnswers
        }
        val shouldClearAttachments = accepted && currentRevision == reservation.draftRevision
        val nextQuestionAttachments = if (shouldClearAttachments) {
            current.draftQuestionAttachments - reservation.questionKey
        } else {
            current.draftQuestionAttachments
        }
        val nextLastSubmissions = if (accepted) {
            current.lastAskSubmissions - reservation.askId
        } else {
            current.lastAskSubmissions
        }
        val nextErrors = if (errorMessage != null) {
            current.actionErrors + (reservation.askId to errorMessage)
        } else {
            current.actionErrors - reservation.askId
        }
        flow.value = current.copy(
            inFlightActionTokens = current.inFlightActionTokens - reservation.askId,
            draftAskAnswers = nextDrafts,
            draftQuestionAttachments = nextQuestionAttachments,
            lastAskSubmissions = nextLastSubmissions,
            actionErrors = nextErrors,
        )
        pruneLocked(keepThreadId = threadId)
    }

    internal fun finishAction(
        threadId: String,
        reservation: ThreadActionReservation,
        errorMessage: String? = null,
        clearLastApprovalDecision: Boolean = false,
    ) = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        if (current.inFlightActionTokens[reservation.actionId] != reservation.token) return@synchronized
        val nextErrors = if (errorMessage != null) {
            current.actionErrors + (reservation.actionId to errorMessage)
        } else {
            current.actionErrors - reservation.actionId
        }
        val nextLastApprovals = if (clearLastApprovalDecision) {
            current.lastApprovalDecisions - reservation.actionId
        } else {
            current.lastApprovalDecisions
        }
        flow.value = current.copy(
            inFlightActionTokens = current.inFlightActionTokens - reservation.actionId,
            actionErrors = nextErrors,
            lastApprovalDecisions = nextLastApprovals,
        )
        pruneLocked(keepThreadId = threadId)
    }

    /**
     * Ownership-checked cancellation cleanup: releases ONLY the exact reservation identified by
     * `(actionId, token)` so a stale completion callback can never free a newer reservation.
     */
    internal fun releaseInFlightAction(
        threadId: String,
        actionId: String,
        token: Long,
    ) = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        if (current.inFlightActionTokens[actionId] == token) {
            flow.value = current.copy(
                inFlightActionTokens = current.inFlightActionTokens - actionId,
            )
            pruneLocked(keepThreadId = threadId)
        }
    }

    fun setActionError(
        threadId: String,
        actionId: String,
        errorMessage: String?,
    ) = synchronized(lock) {
        val flow = getOrCreateLocked(threadId)
        val current = flow.value
        val nextErrors = if (errorMessage != null) {
            current.actionErrors + (actionId to errorMessage)
        } else {
            current.actionErrors - actionId
        }
        flow.value = current.copy(actionErrors = nextErrors)
        pruneLocked(keepThreadId = threadId)
    }

    fun clear() = synchronized(lock) {
        flows.values.forEach { it.value = ThreadDraftEntry() }
        flows.clear()
    }

    fun size(): Int = synchronized(lock) {
        flows.values.count { !it.value.isIdleAndEmpty }
    }

    private fun getOrCreateLocked(threadId: String): MutableStateFlow<ThreadDraftEntry> =
        flows.getOrPut(threadId) { MutableStateFlow(ThreadDraftEntry()) }

    private fun pruneLocked(keepThreadId: String) {
        val iterator = flows.entries.iterator()
        while (flows.size > maxEntries && iterator.hasNext()) {
            val (id, flow) = iterator.next()
            val entry = flow.value
            if (id != keepThreadId &&
                !entry.isSending &&
                entry.inFlightActionTokens.isEmpty() &&
                flow.subscriptionCount.value == 0
            ) {
                iterator.remove()
            }
        }
    }
}

data class ThreadUiState(
    val threadId: String = "",
    val title: String = "Thread",
    val environmentName: String = "",
    val modelLabel: String = "",
    val isStreaming: Boolean = false,
    val isOffline: Boolean = false,
    val isSending: Boolean = false,
    val items: List<ThreadFeedItem> = emptyList(),
    val unreadBelowCount: Int = 0,
    val outbox: List<OutboxMessageItem> = emptyList(),
    val draftText: String = "",
    val attachments: List<ComposerAttachment> = emptyList(),
    val composerSelection: ComposerSelection = ComposerSelection(),
    val availableModels: List<ComposerModelOption> = emptyList(),
    val activeTrigger: ActiveTriggerQuery? = null,
    val autocompleteSuggestions: List<ComposerSuggestion> = emptyList(),
    val popoverState: ComposerPopoverState? = null,
    val expandedToolCallIds: Set<String> = emptySet(),
    val expandedRunFoldIds: Set<String> = emptySet(),
    val expandedWorkGroupIds: Set<String> = emptySet(),
    val expandedSubagentGroupIds: Set<String> = emptySet(),
    val runBoundaries: List<ThreadRunBoundary> = emptyList(),
    val presentationRows: List<ThreadFeedPresentationRow> = emptyList(),
    val subagentPill: SubagentPillSegment? = null,
    val draftAskAnswers: Map<String, String> = emptyMap(),
    val draftQuestionAttachments: Map<QuestionAttachmentKey, List<ComposerAttachment>> = emptyMap(),
    val showModelPickerSheet: Boolean = false,
    val showAttachPickerSheet: Boolean = false,
    val feedbackMessage: String? = null,
    val hasSnapshot: Boolean = false,
    val localWorkspaceAvailable: Boolean = false,
    val inFlightActionIds: Set<String> = emptySet(),
    val actionErrors: Map<String, String> = emptyMap(),
    val feedLoadState: ThreadFeedLoadState =
        if (hasSnapshot) ThreadFeedLoadState.Ready else ThreadFeedLoadState.Loading,
) {
    val canSend: Boolean
        get() = hasSnapshot && !isSending && (draftText.isNotBlank() || attachments.isNotEmpty())

    fun questionAttachments(askId: String, questionId: String = askId): List<ComposerAttachment> =
        draftQuestionAttachments[QuestionAttachmentKey(askId = askId, questionId = questionId)].orEmpty()
}

private val HEADING_PREFIX_REGEX = Regex("""^(#{1,6})\s+(.+)$""")

/**
 * Pure deterministic parser splitting thread message markdown into paragraphs, headings, bullets,
 * and fenced code blocks (supporting unclosed streaming code fences cleanly).
 */
internal fun parseMarkdownBlocks(raw: String): List<MarkdownBlock> {
    if (raw.isEmpty()) return emptyList()
    val lines = raw.lines()
    val blocks = mutableListOf<MarkdownBlock>()
    var i = 0
    while (i < lines.size) {
        val line = lines[i]
        val trimmed = line.trimStart()
        val headingMatch = HEADING_PREFIX_REGEX.matchEntire(trimmed)
        when {
            trimmed.startsWith("```") -> {
                val lang = trimmed.removePrefix("```").trim().takeIf { it.isNotEmpty() }
                val codeLines = mutableListOf<String>()
                i++
                while (i < lines.size && !lines[i].trimStart().startsWith("```")) {
                    codeLines.add(lines[i])
                    i++
                }
                if (i < lines.size && lines[i].trimStart().startsWith("```")) {
                    i++
                }
                blocks.add(MarkdownBlock.CodeBlock(language = lang, code = codeLines.joinToString("\n")))
            }
            headingMatch != null -> {
                val level = headingMatch.groupValues[1].length
                val text = headingMatch.groupValues[2].trim()
                blocks.add(MarkdownBlock.Heading(text = text, level = level))
                i++
            }
            trimmed.startsWith("- ") || trimmed.startsWith("* ") -> {
                blocks.add(MarkdownBlock.Bullet(trimmed.drop(2).trim()))
                i++
            }
            trimmed.isEmpty() -> {
                i++
            }
            else -> {
                val paraLines = mutableListOf(line)
                i++
                while (i < lines.size) {
                    val nextTrimmed = lines[i].trimStart()
                    if (nextTrimmed.isEmpty() ||
                        nextTrimmed.startsWith("```") ||
                        HEADING_PREFIX_REGEX.matches(nextTrimmed) ||
                        nextTrimmed.startsWith("- ") ||
                        nextTrimmed.startsWith("* ")
                    ) {
                        break
                    }
                    paraLines.add(lines[i])
                    i++
                }
                blocks.add(MarkdownBlock.Paragraph(paraLines.joinToString("\n")))
            }
        }
    }
    return blocks
}

/**
 * Detects an active trailing `@mention` or `/slash` token at the end of the draft text.
 */
internal fun detectActiveComposerTrigger(draftText: String): ActiveTriggerQuery? {
    if (draftText.isEmpty() || draftText.last().isWhitespace()) return null
    val lastWhitespace = draftText.lastIndexOfAny(charArrayOf(' ', '\n', '\t'))
    val tokenStart = lastWhitespace + 1
    if (tokenStart >= draftText.length) return null
    val token = draftText.substring(tokenStart)
    val trigger = when (token.firstOrNull()) {
        '@' -> SuggestionTrigger.MENTION
        '/' -> if (tokenStart == 0) SuggestionTrigger.SLASH else null
        else -> null
    } ?: return null
    return ActiveTriggerQuery(
        trigger = trigger,
        startIndex = tokenStart,
        query = token.drop(1).lowercase(),
    )
}

internal fun filterComposerSuggestions(
    suggestions: List<ComposerSuggestion>,
    activeTrigger: ActiveTriggerQuery?,
): List<ComposerSuggestion> {
    if (activeTrigger == null) return emptyList()
    return suggestions.filter { item ->
        item.trigger == activeTrigger.trigger &&
            (activeTrigger.query.isEmpty() ||
                item.title.lowercase().contains(activeTrigger.query) ||
                item.subtitle.lowercase().contains(activeTrigger.query))
    }
}

/** Git controls show only once the thread is known to have a local workspace (pass 7 N8-304). */
internal fun threadLocalWorkspaceAvailable(snapshot: ThreadDetailSnapshot?): Boolean =
    snapshot?.localWorkspaceAvailable == true
