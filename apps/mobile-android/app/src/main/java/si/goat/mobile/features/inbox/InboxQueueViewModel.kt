package si.goat.mobile.features.inbox

import android.content.Context
import androidx.compose.runtime.staticCompositionLocalOf
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.joinAll
import kotlinx.coroutines.launch
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.InboxPhase
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.responseCapability

/** RN InboxTabScreen.tsx:75, 475-575. */
fun interface InboxUndoClock { suspend fun waitForUndo() }

data class InboxQuestionDraft(val selected: List<String> = emptyList(), val custom: String? = null)
data class InboxDraftKey(val itemId: String, val kind: InboxQueueKind, val machineId: String, val environmentId: String?, val threadId: String, val requestId: String?)
data class InboxPendingApproval(val item: InboxQueueItem, val decision: String)
data class InboxPresentationState(
    val mode: InboxDisplayMode = InboxDisplayMode.GROUPED,
    val kind: InboxQueueKind? = null,
    val focusedId: String? = null,
    val skipped: List<String> = emptyList(),
    val searchQuery: String = "",
)
data class InboxActionState(
    val pending: Map<String, InboxPendingApproval> = emptyMap(),
    val busy: Set<String> = emptySet(),
    val drafts: Map<InboxDraftKey, Map<String, InboxQuestionDraft>> = emptyMap(),
    val decisionDrafts: Map<InboxDraftKey, String> = emptyMap(),
    val openedHandoffs: Map<String, InboxHandoffHuman> = emptyMap(),
    /** Which request each of [openedHandoffs] belongs to. Another one can come under the same item id. */
    val openedHandoffRequests: Map<String, String> = emptyMap(),
    val errors: Map<String, String> = emptyMap(),
    /** Requests refused because their machine runs an older GOAT 2. */
    val outdated: Set<String> = emptySet(),
) {
    /** What the person sees of a handoff they took over, or null when this request was not taken over. */
    fun openedHandoff(item: InboxQueueItem): InboxHandoffHuman? = openedHandoffs[item.id]?.takeIf { openedHandoffRequests[item.id] == item.requestId }
}

/** Process-level biometric authorizer passed from [si.goat.mobile.app.MainActivity] into Inbox & Decisions (`S4-02`). */
val LocalInboxBiometricAuthorizer = staticCompositionLocalOf<InboxBiometricAuthorizer> {
    FailClosedInboxBiometricAuthorizer()
}

/** Holds request drafts and RN's timed grouped decisions; the client remains authoritative. */
class InboxQueueViewModel(
    private val client: InboxQueueClient,
    private val scope: CoroutineScope,
    private val clock: InboxUndoClock = InboxUndoClock { delay(3_500) },
    private val biometricAuthorizer: InboxBiometricAuthorizer? = null,
) {
    private val sideChats = InboxSideChats.of(client)
    private val state = MutableStateFlow(InboxActionState())
    val actions = state.asStateFlow()
    private val presentationState = MutableStateFlow(InboxPresentationState())
    val presentation = presentationState.asStateFlow()
    private val timers = mutableMapOf<String, Job>()
    private val sends = mutableSetOf<Job>()
    private val closing = mutableMapOf<String, Job>()
    private val handoffGenerations = mutableMapOf<String, Long>()
    @Volatile private var handoffClipboard: HandoffExpiringClipboard? = null

    fun clipboardFor(context: Context): HandoffExpiringClipboard =
        handoffClipboard ?: HandoffExpiringClipboard(context).also { handoffClipboard = it }

    fun attachHandoffClipboardForTest(clipboard: HandoffExpiringClipboard) {
        handoffClipboard = clipboard
    }

    fun clearOpenedHandoffs(clearClipboard: Boolean = true) {
        val ids = (handoffGenerations.keys + state.value.openedHandoffs.keys).toList()
        ids.forEach { id -> handoffGenerations[id] = (handoffGenerations[id] ?: 0L) + 1L }
        state.update { it.copy(openedHandoffs = emptyMap(), openedHandoffRequests = emptyMap()) }
        if (clearClipboard) handoffClipboard?.clearNow()
    }

    init {
        scope.launch {
            client.inboxQueue.collect { queue ->
                val items = queue.items + listOfNotNull(queue.checkingItem)
                val live = items.map(::draftKey).toSet()
                val liveIds = items.map { it.id }.toSet()
                val removedHandoff = state.value.openedHandoffs.keys.any { it !in liveIds }
                state.update {
                    val mergedHandoffs = LinkedHashMap<String, InboxHandoffHuman>()
                    val handoffRequests = it.openedHandoffRequests.filterKeys { id -> id in liveIds }.toMutableMap()
                    for ((id, human) in it.openedHandoffs) {
                        if (id in liveIds) mergedHandoffs[id] = human
                    }
                    for (item in items) {
                        // An update from before the answer can arrive after it. What only this person may see must not come back with it.
                        val liveHuman = item.handoffHuman?.takeIf { item.requestState == InboxPhase.READY }
                        if (liveHuman != null) {
                            mergedHandoffs[item.id] = liveHuman
                            handoffRequests[item.id] = item.requestId.orEmpty()
                        }
                    }
                    it.copy(
                        drafts = it.drafts.filterKeys { key -> key in live },
                        decisionDrafts = it.decisionDrafts.filterKeys { key -> key in live },
                        openedHandoffs = mergedHandoffs,
                        openedHandoffRequests = handoffRequests,
                        errors = it.errors.filterKeys { id -> id in liveIds },
                        outdated = it.outdated.filterTo(HashSet()) { id -> id in liveIds },
                    )
                }
                if (removedHandoff) handoffClipboard?.clearNow()
            }
        }
    }

    private fun draftKey(item: InboxQueueItem) = InboxDraftKey(item.id, item.kind, item.machineId, item.environmentId, item.threadId, item.requestId)

    fun updatePresentation(transform: (InboxPresentationState) -> InboxPresentationState) {
        presentationState.update(transform)
    }

    private fun current(item: InboxQueueItem): InboxQueueItem? {
        val ref = item.requestRef() ?: return null
        return client.inboxQueue.value.items.find {
            it.kind == item.kind && it.requestRef() == ref
        }
    }

    private fun enabled(item: InboxQueueItem, allowPending: Boolean = false): Boolean = item.canOperate && !item.paused &&
        !item.responding && item.id !in state.value.busy && (allowPending || item.id !in state.value.pending)

    /** RN grouped approval stages, while Focus responds immediately: InboxTabScreen.tsx:530-575, 1138-1145. */
    fun approve(item: InboxQueueItem, decision: String, grouped: Boolean): Boolean {
        val live = current(item) ?: return false
        val options = if (grouped) live.groupedApprovalOptions else inboxFocusApprovalOptions(live)
        val capability = live.isApprovalLive(grouped)
        if (live.kind != InboxQueueKind.APPROVAL || !enabled(live, allowPending = !grouped) || !capability ||
            options.none { it.decision == decision } || live.groupedApprovalOptions.none { it.decision == decision }) return false
        if (!grouped) {
            sendApproval(live, decision, grouped = false)
            return true
        }
        state.update { it.copy(pending = it.pending + (live.id to InboxPendingApproval(live, decision)), errors = it.errors - live.id) }
        timers[live.id] = scope.launch { clock.waitForUndo(); commit(live.id) }
        return true
    }

    fun undo(id: String): Boolean {
        if (id !in state.value.pending) return false
        timers.remove(id)?.cancel()
        state.update { it.copy(pending = it.pending - id) }
        return true
    }

    private fun commit(id: String) {
        val pending = state.value.pending[id] ?: return
        timers.remove(id)
        // Marks the request busy before it is no longer pending, so nobody takes it for finished in between.
        sendApproval(pending.item, pending.decision, grouped = true)
        state.update { it.copy(pending = it.pending - id) }
    }

    private fun sendApproval(item: InboxQueueItem, decision: String, grouped: Boolean) {
        perform(item.id) {
            val preLive = current(item)
            val preOptions = preLive?.let { if (grouped) it.groupedApprovalOptions else inboxFocusApprovalOptions(it) }.orEmpty()
            val preCapable = preLive?.responseCapability == InboxResponseCapability.LIVE
            if (preLive == null || !preLive.canOperate || preLive.paused || preLive.responding || !preCapable ||
                preOptions.none { it.decision == decision } || preLive.groupedApprovalOptions.none { it.decision == decision }) {
                return@perform CoreActionResult.Rejected("This decision is no longer available to answer. Open its thread to continue.")
            }
            val isApproving = decision in setOf("accept", "acceptForSession", "acceptAlways")
            val authorizer = biometricAuthorizer
            if (isApproving && preLive.requiresBiometricPolicy() && authorizer != null) {
                when (val authOutcome = authorizer.authorizeApproval("Authenticate to approve: ${preLive.title}")) {
                    InboxBiometricOutcome.Authorized -> Unit
                    InboxBiometricOutcome.Cancelled -> return@perform CoreActionResult.Rejected("Biometric approval cancelled.")
                    is InboxBiometricOutcome.Denied -> return@perform CoreActionResult.Rejected(authOutcome.detail)
                    is InboxBiometricOutcome.Unavailable -> return@perform CoreActionResult.Rejected(authOutcome.detail)
                }
            }
            val live = current(item)
            val options = live?.let { if (grouped) it.groupedApprovalOptions else inboxFocusApprovalOptions(it) }.orEmpty()
            val capable = live?.responseCapability == InboxResponseCapability.LIVE
            if (live == null || !live.canOperate || live.paused || live.responding || !capable ||
                options.none { it.decision == decision } || live.groupedApprovalOptions.none { it.decision == decision }) {
                CoreActionResult.Rejected("This decision is no longer available to answer. Open its thread to continue.")
            } else client.respondInboxApproval(requireNotNull(live.requestRef()), decision)
        }
    }

    /** RN userInputDraft.ts:109-181; choosing an option edits a draft, never submits. */
    fun select(item: InboxQueueItem, question: InboxQuestion, value: String) {
        val live = current(item) ?: return
        if (!enabled(live) || !live.isRequestLive() ||
            live.questions.none { it == question } || question.options.none { it.answerValue() == value }) return
        val previous = draft(item, question)
        val selected = if (!question.multiSelect) listOf(value) else if (value in previous.selected)
            previous.selected - value else previous.selected + value
        putDraft(item, question.id, InboxQuestionDraft(selected, ""))
    }

    fun custom(item: InboxQueueItem, question: InboxQuestion, value: String) {
        val live = current(item) ?: return
        if (!enabled(live) || !live.isRequestLive() ||
            live.questions.none { it == question } || !question.allowCustomAnswer) return
        val previous = draft(item, question)
        putDraft(item, question.id, previous.copy(selected = if (value.isNotBlank() || question.initialAnswer != null) emptyList() else previous.selected, custom = value))
    }

    fun draft(item: InboxQueueItem, question: InboxQuestion): InboxQuestionDraft =
        state.value.drafts[draftKey(item)]?.get(question.id) ?: InboxQuestionDraft(custom = question.initialAnswer)

    private fun putDraft(item: InboxQueueItem, questionId: String, draft: InboxQuestionDraft) {
        val key = draftKey(item)
        state.update { it.copy(drafts = it.drafts + (key to (it.drafts[key].orEmpty() + (questionId to draft)))) }
    }

    fun answers(item: InboxQueueItem): Map<String, InboxQuestionAnswer>? {
        val result = mutableMapOf<String, InboxQuestionAnswer>()
        for (question in item.questions) {
            val draft = draft(item, question)
            val custom = if (!question.allowCustomAnswer) null else if (question.initialAnswer != null) draft.custom else draft.custom?.trim()?.takeIf { it.isNotEmpty() }
            val offered = question.options.map { it.answerValue() }.toSet()
            val selected = draft.selected.filter { it in offered }.distinct()
            val answer = when {
                !custom.isNullOrEmpty() -> InboxQuestionAnswer.Single(custom)
                selected.isNotEmpty() && question.multiSelect -> InboxQuestionAnswer.Multiple(selected)
                selected.isNotEmpty() -> InboxQuestionAnswer.Single(selected.first())
                custom != null -> InboxQuestionAnswer.Single(custom)
                else -> null
            }
            if (answer == null && !question.optional) return null
            if (answer != null) result[question.id] = answer
        }
        // Nothing answered is nothing to send, when every question may be left out.
        return result.takeUnless { item.questions.all { it.optional } && result.values.all { it.isBlank() } }
    }

    private fun InboxQuestionAnswer.isBlank(): Boolean = when (this) {
        is InboxQuestionAnswer.Single -> value.isBlank()
        is InboxQuestionAnswer.Multiple -> values.isEmpty()
    }

    /** Whether Submit opens the thread's side chat, because a typed answer is "/side ..." (RN useDecisionInbox.ts onSubmit). */
    fun opensSideChat(item: InboxQueueItem): Boolean = sideChatCommand(item) != null

    private fun sideChatCommand(item: InboxQueueItem): InboxSideChatCommand? =
        sideChats?.commandIn(item) { question -> draft(item, question).custom.takeIf { question.allowCustomAnswer } }

    /** Sends the answers. A "/side ..." answer opens the side chat through [onOpenThread] and leaves the question pending. */
    fun submit(item: InboxQueueItem, onOpenThread: ((threadId: String) -> Unit)? = null) {
        val live = current(item) ?: return
        if (live.kind != InboxQueueKind.QUESTION || !enabled(live) || !live.isRequestLive()) return
        val command = if (onOpenThread == null) null else sideChatCommand(live)
        if (sideChats != null && command != null && onOpenThread != null) {
            perform(live.id) {
                when (val opened = sideChats.open(live, command.prompt)) {
                    is InboxSideChatResult.Refused -> CoreActionResult.Rejected(opened.message, reason = opened.reason)
                    is InboxSideChatResult.Opened -> {
                        putDraft(live, command.question.id, draft(live, command.question).copy(custom = ""))
                        onOpenThread(opened.threadId)
                        CoreActionResult.Accepted
                    }
                }
            }
            return
        }
        val answers = answers(live) ?: return
        perform(live.id) {
            val latest = current(live)
            val result = if (latest == null || !latest.canOperate || latest.paused || latest.responding ||
                !latest.isRequestLive() || latest.questions != live.questions) {
                CoreActionResult.Rejected("This decision is no longer available to answer. Open its thread to continue.")
            } else client.answerInboxQuestions(requireNotNull(latest.requestRef()), answers)
            if (result == CoreActionResult.Accepted) state.update { it.copy(drafts = it.drafts - draftKey(live)) }
            result
        }
    }

    /** Closes a question without an answer. The host takes "cancel" for it, as from the thread's own card. */
    fun dismissQuestion(item: InboxQueueItem) {
        val live = current(item) ?: return
        if (!live.isDismissibleQuestion() || !enabled(live)) return
        perform(live.id) {
            val latest = current(live)
            val result = if (latest == null || !latest.canOperate || latest.paused || latest.responding || !latest.isDismissibleQuestion()) {
                CoreActionResult.Rejected("This decision is no longer available to answer. Open its thread to continue.")
            } else client.respondInboxApproval(requireNotNull(latest.requestRef()), "cancel")
            if (result == CoreActionResult.Accepted) state.update { it.copy(drafts = it.drafts - draftKey(live)) }
            result
        }
    }

    fun answerDecision(item: InboxQueueItem, optionId: String) {
        val live = current(item) ?: return
        if (live.kind != InboxQueueKind.DECISION || !enabled(live) || !live.isRequestLive() ||
            live.decisionOptions.none { it.id == optionId }) return
        perform(live.id) {
            val latest = current(live)
            if (latest == null || !latest.canOperate || latest.paused || latest.responding ||
                !latest.isRequestLive() || latest.decisionOptions.none { it.id == optionId })
                CoreActionResult.Rejected("This decision is no longer available to answer. Open its thread to continue.")
            else client.answerInboxDecision(requireNotNull(latest.requestRef()), optionId)
        }
    }

    fun decisionChoice(item: InboxQueueItem): String? = state.value.decisionDrafts[draftKey(item)] ?: item.decisionRecommended

    fun chooseDecision(item: InboxQueueItem, optionId: String) {
        val live = current(item) ?: return
        if (live.kind != InboxQueueKind.DECISION || !enabled(live) || !live.isRequestLive() ||
            live.decisionOptions.none { it.id == optionId }) return
        state.update { it.copy(decisionDrafts = it.decisionDrafts + (draftKey(live) to optionId)) }
    }

    fun handoff(item: InboxQueueItem, action: InboxHandoffAction) {
        val rawLive = current(item) ?: return
        fun withOpened(item: InboxQueueItem): InboxQueueItem {
            val human = state.value.openedHandoff(item)
            return if (human == null || item.handoffOpened) item else item.copy(handoffOpened = true, handoffHuman = human)
        }
        val live = withOpened(rawLive)
        if (!enabled(live) || !live.allowsHandoff(action)) return
        val gen = (handoffGenerations[live.id] ?: 0L) + 1L
        handoffGenerations[live.id] = gen
        perform(live.id) {
            val latest = current(live)?.let(::withOpened)
            if (latest == null || !latest.allowsHandoff(action)) {
                CoreActionResult.Rejected("This decision is no longer available to answer. Open its thread to continue.")
            } else try {
                if (action == InboxHandoffAction.OPENED) {
                    when (val opened = client.openInboxHandoff(requireNotNull(latest.requestRef()))) {
                        is CoreValueResult.Success -> {
                            val resolved = current(live)?.handoffHuman ?: opened.value
                            if (handoffGenerations[live.id] == gen && current(live) != null) {
                                state.update { it.copy(
                                    openedHandoffs = it.openedHandoffs + (live.id to resolved),
                                    openedHandoffRequests = it.openedHandoffRequests + (live.id to live.requestId.orEmpty()),
                                ) }
                            }
                            CoreActionResult.Accepted
                        }
                        is CoreValueResult.Failure -> CoreActionResult.Rejected(
                            opened.message.ifBlank { "Could not open this handoff. Check its status and your permissions." },
                            reason = opened.errorCode,
                        )
                    }
                } else {
                    when (val res = client.respondInboxHandoff(requireNotNull(latest.requestRef()), action)) {
                        CoreActionResult.Accepted -> {
                            handoffGenerations[live.id] = (handoffGenerations[live.id] ?: 0L) + 1L
                            state.update { it.copy(openedHandoffs = it.openedHandoffs - live.id, openedHandoffRequests = it.openedHandoffRequests - live.id) }
                            handoffClipboard?.clearNow()
                            CoreActionResult.Accepted
                        }
                        is CoreActionResult.Rejected -> res.copy(message = res.message.ifBlank { "Could not answer the request. Try again." })
                        is CoreActionResult.Unavailable -> CoreActionResult.Unavailable(res.reason.ifBlank { "Could not answer the request. Try again." })
                        is CoreActionResult.QueuedOffline -> CoreActionResult.QueuedOffline(res.outboxId, res.message.ifBlank { "Could not answer the request. Try again." })
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                CoreActionResult.Rejected("Could not answer the request. Try again.")
            }
        }
    }

    /** The first focus only marks the request opened. It never submits form data. */
    fun markSecretOpened(item: InboxQueueItem) {
        val ref = item.requestRef() ?: return
        scope.launch {
            val latest = current(item) ?: return@launch
            if (latest.kind != InboxQueueKind.SECRET || !enabled(latest) || !latest.secretCanAnswer || !latest.isRequestLive() ||
                !latest.secretPendingHandoff) return@launch
            try {
                if (client.openInboxSecret(ref) != CoreActionResult.Accepted && current(item) != null)
                    setError(item.id, "Could not open this handoff. Check its status and your permissions.")
            } catch (e: CancellationException) { throw e }
            catch (_: Exception) {
                if (current(item) != null) setError(item.id, "Could not open this handoff. Check its status and your permissions.")
            }
        }
    }

    fun secret(item: InboxQueueItem, answer: InboxSecretReply, onAccepted: () -> Unit = {}) {
        val live = current(item) ?: return
        if (!enabled(live) || !live.acceptsSecret(answer)) return
        perform(live.id) {
            try {
                val latest = current(live)
                val declines = answer.kind == "decline"
                if (latest == null && declines) CoreActionResult.Accepted
                else if (latest == null || !latest.acceptsSecret(answer))
                    CoreActionResult.Rejected("Could not answer the request. Try again.")
                else when (val res = client.answerInboxSecret(requireNotNull(latest.requestRef()), answer)) {
                    CoreActionResult.Accepted -> { onAccepted(); CoreActionResult.Accepted }
                    // Somebody else ended it first, or the first try arrived after all. There is nothing left to decline.
                    is CoreActionResult.Rejected -> if (declines && res.reason == "request_not_found") CoreActionResult.Accepted else res.takeIf { isMachineOutdated(it.reason, it.message) }
                        ?: CoreActionResult.Rejected("Could not answer the request. Try again.")
                    else -> CoreActionResult.Rejected("Could not answer the request. Try again.")
                }
            } catch (e: CancellationException) { throw e
            } catch (_: Exception) { CoreActionResult.Rejected("Could not answer the request. Try again.") }
        }
    }

    private fun perform(id: String, operation: suspend () -> CoreActionResult) {
        if (id in state.value.busy) return
        state.update { it.copy(busy = it.busy + id, pending = it.pending - id, errors = it.errors - id, outdated = it.outdated - id) }
        val job = scope.launch {
            try {
                val result = operation()
                val error = when (result) {
                    CoreActionResult.Accepted -> null
                    is CoreActionResult.Rejected -> result.message
                    is CoreActionResult.Unavailable -> result.reason
                    is CoreActionResult.QueuedOffline -> result.message
                }
                setError(id, error)
                if (result is CoreActionResult.Rejected && isMachineOutdated(result.reason, result.message)) state.update { it.copy(outdated = it.outdated + id) }
            } catch (e: CancellationException) { throw e
            } catch (e: Exception) {
                setError(id, e.message?.trim()?.takeIf(String::isNotEmpty) ?: "Could not send answer.")
            } finally { state.update { it.copy(busy = it.busy - id) } }
        }
        sends += job
        job.invokeOnCompletion { sends -= job }
    }

    /** Reads the request of an open card. A card that is complete needs nothing. */
    fun openRequest(item: InboxQueueItem) {
        closing.remove(item.id)?.cancel()
        client.openInboxRequest(item.id)
    }

    /** The card closed. An answer that can still be undone, or is on its way, needs its request until it is sent. */
    fun closeRequest(item: InboxQueueItem) {
        val id = item.id
        closing.remove(id)?.cancel()
        fun isInUse(state: InboxActionState) = id in state.pending || id in state.busy
        if (!isInUse(state.value)) return client.closeInboxRequest(id)
        val job = scope.launch { state.first { !isInUse(it) } }
        closing[id] = job
        // Also when the page goes away first and takes this scope along. A card that opened again removed the job.
        job.invokeOnCompletion {
            if (closing[id] === job) {
                closing.remove(id)
                client.closeInboxRequest(id)
            }
        }
    }

    fun retryRequest(item: InboxQueueItem) = client.retryInboxRequest(item.id)

    /** Forgets a refusal so the request can be answered again. */
    fun clearError(id: String) = state.update { it.copy(errors = it.errors - id, outdated = it.outdated - id) }

    private fun setError(id: String, error: String?) {
        val queue = client.inboxQueue.value
        val stillPresent = queue.items.any { it.id == id } || queue.checkingItem?.id == id
        state.update { it.copy(errors = if (error == null || !stillPresent) it.errors - id else it.errors + (id to error)) }
    }

    /** RN flushes pending approvals on tab blur/unmount (InboxTabScreen.tsx:507-524). */
    fun flush() {
        timers.values.forEach { it.cancel() }
        timers.clear()
        state.value.pending.keys.toList().forEach(::commit)
    }

    fun close() {
        flush()
        clearOpenedHandoffs()
        scope.launch { (sends + closing.values).toList().joinAll(); scope.cancel() }
    }
}

fun InboxQuestionOption.answerValue(): String = value ?: label.trim()
