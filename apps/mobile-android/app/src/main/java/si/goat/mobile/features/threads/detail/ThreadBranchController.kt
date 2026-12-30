package si.goat.mobile.features.threads.detail

import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import java.util.concurrent.ConcurrentHashMap
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.QuotedReplies
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.secrets.ComposerSecretReferences
import si.goat.mobile.features.secrets.takeKeysIntoEdit
import si.goat.mobile.features.threads.ThreadControlExtendedOpsCodec
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.composer.ComposerMentionLinks

/** Where Fork on a user message starts: the end of the turn before it (web `userMessageFork.ts`). */
internal sealed interface ThreadForkPoint {
    data class After(val runId: String) : ThreadForkPoint
    data object FirstMessage : ThreadForkPoint
    data object NotLoaded : ThreadForkPoint
}

/** What the message footers, the switcher and the banner draw. */
internal data class ThreadBranchUiState(
    val projection: ThreadBranchProjection = ThreadBranchProjection.LINEAR,
    val messages: ThreadBranchMessages = ThreadBranchMessages.EMPTY,
    val availability: ThreadBranchAvailability = ThreadBranchAvailability(),
    val canOperate: Boolean = false,
    val isRunning: Boolean = false,
    val isMutating: Boolean = false,
) {
    /** Whether Edit, the switcher and Return show at all. They stay in place but disabled while a turn runs, as on the web. */
    val showsControls: Boolean get() = availability.canBranch && canOperate
    val isIdle: Boolean get() = !isRunning && !isMutating
    val canUseControls: Boolean get() = showsControls && isIdle

    /** A phone that may only read cannot make a thread either. */
    val canFork: Boolean get() = canOperate && isIdle

    /** The turn an edit of this message replaces, or null when it cannot be edited here. */
    fun editRunId(messageId: String): String? {
        if (!showsControls || messageId !in messages.editableMessageIds) return null
        return messages.runIdByMessageId[messageId]?.takeUnless(projection::isAbandoned)
    }

    fun siblings(messageId: String): ThreadBranchSiblings? {
        if (!showsControls || messageId in messages.steerMessageIds) return null
        return messages.runIdByMessageId[messageId]?.let(projection.siblingsByRunId::get)
    }

    /** Fork makes a new thread and needs no branch support. Null for steers and messages no person wrote. */
    fun forkPoint(messageId: String): ThreadForkPoint? = when (val parent = messages.parentOf(messageId)) {
        null -> null
        is ThreadBranchParent.Run -> ThreadForkPoint.After(parent.runId)
        ThreadBranchParent.Start -> ThreadForkPoint.FirstMessage
        ThreadBranchParent.NotLoaded -> ThreadForkPoint.NotLoaded
    }
}

/** What restoring files would change, computed by the computer without writing anything. */
internal sealed interface ThreadBranchFilePlan {
    data object Loading : ThreadBranchFilePlan
    data class Ready(
        val hash: String, val created: Int, val modified: Int, val deleted: Int, val editedOutside: Int,
        val files: List<ThreadRestoreFile> = emptyList(),
    ) : ThreadBranchFilePlan
    data class Refused(val message: String) : ThreadBranchFilePlan
}

/** The host applies exactly the plan the person saw, so the turn never travels without the plan's hash. */
internal data class ThreadBranchRestore(val checkpointTurn: Int, val planHash: String)

/** The message being edited. It keeps the typed text until the host took it or the person cancels. */
internal data class ThreadBranchEdit(
    val messageId: String,
    val runId: String,
    val draft: TextFieldValue,
    /** The ready checkpoint of the turn before the message. Null offers no file restore. */
    val checkpointTurn: Int? = null,
    val restoresFiles: Boolean = false,
    val plan: ThreadBranchFilePlan? = null,
    /** Files changed after the last plan, so this one is new. */
    val isPlanRenewed: Boolean = false,
    val error: String? = null,
    /** Secrets the message names. They show as chips, because the draft must not hold their markup. */
    val secretNames: List<String> = emptyList(),
    /** What the message quotes. An edit changes only the words, so the quote stays with them. */
    val quote: QuotedMessage? = null,
    /** The computer's own id of the message. */
    val inputId: String? = null,
    /** The message as it was sent. */
    val original: String = draft.text,
) {
    val hasEdits: Boolean get() = draft.text != original
    val restore: ThreadBranchRestore?
        get() = (plan as? ThreadBranchFilePlan.Ready)?.takeIf { restoresFiles }?.let { ready -> checkpointTurn?.let { ThreadBranchRestore(it, ready.hash) } }
}

/**
 * Edit, Fork, branch switching and the way back of one open thread (iOS `ThreadDetailViewModel+Branches.swift`). It lives
 * as long as the thread's session, so turning the phone keeps a half-written edit and a request on its way.
 */
@Stable
internal class ThreadBranchController(
    private val coreClient: GoatCoreClient,
    private val threadKey: String,
    private val scope: CoroutineScope,
    private val drafts: ThreadDraftStore?,
    canOperate: Flow<Boolean>,
    private val onFeedback: (String) -> Unit,
    private val text: (Int) -> String,
    /** Whether the computer takes the id of the edited message. */
    private val readsEditedInput: () -> Boolean = { readsQuotedReply(coreClient, HostScopedThreadId.parse(threadKey).environmentId) },
) {
    private val scoped = HostScopedThreadId.parse(threadKey)
    private val dispatcher = ThreadMessageBranchDispatcher(coreClient, threadKey, scope, onOpenThread = null, onFeedback = onFeedback)
    private val mutating = MutableStateFlow(false)
    private var checkpointJob: Job? = null
    private var planJob: Job? = null

    /** Opens the forked thread. Null hides Fork. The screen sets it, because the navigator changes with the activity. */
    var onOpenThread: ((String) -> Unit)? by mutableStateOf(null)

    var edit: ThreadBranchEdit? by mutableStateOf(null)
        private set

    val state: StateFlow<ThreadBranchUiState> = combine(
        ThreadLogFactsStore.version,
        ThreadBranchAvailabilityResolver.observe(coreClient, scoped.environmentId).map { it.takeIf { dispatcher.isAvailable } ?: ThreadBranchAvailability() },
        coreClient.observeThread(threadKey).map { it?.isStreaming == true }.distinctUntilChanged(),
        canOperate.distinctUntilChanged(),
        mutating,
    ) { _, availability, isRunning, operates, isMutating ->
        ThreadBranchUiState(
            projection = ThreadLogFactsStore.branchesFor(scoped.threadId),
            messages = ThreadLogFactsStore.branchMessagesFor(scoped.threadId),
            availability = availability, canOperate = operates, isRunning = isRunning, isMutating = isMutating,
        )
    }.stateIn(scope, SharingStarted.Eagerly, ThreadBranchUiState())

    init {
        ThreadBranchHostStore.attach()
        scope.launch { ThreadBranchAvailabilityResolver.askWhileUnknown(coreClient, scoped.environmentId) }
        // The log can name the active branch before the thread knows that it has older pages.
        val hasOlderPages = coreClient.observeThread(threadKey).map { it?.hasMoreHistory == true }
        scope.launch {
            combine(state, hasOlderPages) { now, hasOlder -> now.projection.isActiveBranchMissing && hasOlder }
                .distinctUntilChanged().collect { if (it) loadActiveBranch() }
        }
    }

    // ---- Edit ----

    fun beginEdit(messageId: String, draft: String) {
        val now = state.value
        val runId = now.editRunId(messageId) ?: return
        if (!now.canUseControls) return
        cancelJobs()
        val (text, secretNames) = ComposerSecretReferences.strip(draft)
        val message = coreClient.observeThread(threadKey).value?.items?.firstOrNull { it.id == messageId }
        edit = ThreadBranchEdit(
            messageId, runId, TextFieldValue(text, TextRange(text.length)), secretNames = secretNames,
            quote = message?.quote, inputId = message?.hostMessageId,
        )
        checkpointJob = scope.launch {
            // The computer can say that it restores files while the sheet is already open.
            val parent = state.first { it.availability.canRestoreFiles }.messages.parentOf(messageId) ?: return@launch
            val answer = callBranchHost(coreClient, threadKey, "vcs_diff", JSONObject().put("scope", "turn").put("ignoreWhitespace", true), null)
            // Without a checkpoint list there is nothing to offer, and the message can still be sent.
            val list = (answer as? CoreValueResult.Success)?.value ?: return@launch
            val turn = readyCheckpointTurn(list, parent)
            updateEdit(messageId) { it.copy(checkpointTurn = turn) }
        }
    }

    fun updateDraft(next: TextFieldValue) {
        if (mutating.value) return
        edit = edit?.let {
            val (draft, names) = takeKeysIntoEdit(threadKey, it.draft, ComposerMentionLinks.keepWhole(it.draft, next), it.secretNames)
            it.copy(draft = draft, secretNames = names)
        }
    }

    fun cancelEdit() {
        if (mutating.value) return
        cancelJobs()
        edit = null
    }

    fun setRestoresFiles(enabled: Boolean) {
        if (mutating.value) return
        planJob?.cancel()
        if (enabled) loadPlan(isRenewed = false) else edit = edit?.copy(restoresFiles = false, plan = null, isPlanRenewed = false)
    }

    private fun loadPlan(isRenewed: Boolean) {
        val current = edit ?: return
        val turn = current.checkpointTurn ?: return
        edit = current.copy(restoresFiles = true, plan = ThreadBranchFilePlan.Loading, isPlanRenewed = isRenewed, error = null)
        planJob = scope.launch {
            val plan = requestPlan(turn)
            // A refused plan turns the switch off: the message can still be sent without the files.
            updateEdit(current.messageId) { it.copy(plan = plan, restoresFiles = plan is ThreadBranchFilePlan.Ready) }
        }
    }

    private suspend fun requestPlan(turn: Int): ThreadBranchFilePlan {
        val params = ThreadControlExtendedOpsCodec.checkpointRestoreParams(threadKey, "turn:$turn", dryRun = true)
            ?: return ThreadBranchFilePlan.Refused(text(R.string.b23_branch_plan_failed))
        val root = when (val answer = callBranchHost(coreClient, threadKey, "checkpoint_restore", params, null)) {
            is CoreValueResult.Failure -> return ThreadBranchFilePlan.Refused(answer.message.ifBlank { text(R.string.b23_branch_plan_failed) })
            is CoreValueResult.Success -> answer.value
        }
        val result = ThreadControlExtendedOpsCodec.parseCheckpointRestoreResult(root)
        val plan = result.raw.optJSONObject("plan")
        val refusal = result.raw.optJSONObject("refusal") ?: plan?.optJSONObject("restoreBlocked")
        val hash = result.planHash
        if (refusal != null || result.status != "planned" || hash == null) {
            return ThreadBranchFilePlan.Refused(refusal?.optString("message").orEmpty().ifBlank { text(R.string.b23_branch_plan_failed) })
        }
        return ThreadBranchFilePlan.Ready(hash, result.created, result.modified, result.deleted, plan?.optJSONArray("dirtyConflicts")?.length() ?: 0,
            files = plan?.let(ThreadRestoreFiles::of).orEmpty())
    }

    /** The turn being edited was already replaced, for example by a send whose answer got lost. Sending again would run it twice. */
    fun isReplaced(state: ThreadBranchUiState, edit: ThreadBranchEdit): Boolean = state.projection.isAbandoned(edit.runId)

    /** Send waits for a file plan that was asked for, so files are never restored or skipped behind the person's back. */
    fun canSend(state: ThreadBranchUiState, edit: ThreadBranchEdit): Boolean = state.canUseControls && (edit.draft.text.isNotBlank() || edit.secretNames.isNotEmpty()) &&
        !isReplaced(state, edit) &&
        (!edit.restoresFiles || (state.availability.canRestoreFiles && edit.restore != null))

    fun sendEdit() {
        val current = edit ?: return
        if (!canSend(state.value, current)) return
        val typed = ComposerContextWire.expandCapabilities(ComposerSecretReferences.outgoingText(current.draft.text.trim(), current.secretNames))
        if (typed == null) {
            edit = current.copy(error = ComposerContextWire.REFUSED)
            return
        }
        if (!mutating.compareAndSet(expect = false, update = true)) return
        edit = current.copy(error = null)
        // The computer keeps a quote that has a field of its own. One that was written above the words goes back there.
        val words = QuotedReplies.written(current.quote?.takeIf { it.isWrittenInText }, typed)
        val request = ThreadBranchRequests.key(threadKey, current.runId, words, current.restore, current.inputId)
        val inputId = current.inputId?.takeIf { readsEditedInput() }
        dispatcher.editAndResend(current.runId, words, current.restore, ThreadBranchRequests.idFor(request), inputId) { outcome ->
            // Without an answer the same edit goes out under the same id, and the computer does not run it again.
            if (outcome !is ThreadBranchOutcome.Failed || !outcome.isUnanswered) ThreadBranchRequests.answered(request)
            mutating.value = false
            when {
                outcome is ThreadBranchOutcome.Done -> edit = edit?.takeUnless { it.messageId == current.messageId }
                outcome is ThreadBranchOutcome.Failed && outcome.isStalePlan -> loadPlan(isRenewed = true)
                outcome is ThreadBranchOutcome.Failed -> updateEdit(current.messageId) {
                    it.copy(error = outcome.message.orEmpty().ifBlank { text(R.string.b23_branch_rewind_failed) })
                }
            }
        }
    }

    // ---- Switch and fork ----

    fun switchBranch(targetRunId: String) {
        if (!state.value.canUseControls || !mutating.compareAndSet(expect = false, update = true)) return
        dispatcher.switchBranch(targetRunId) { outcome ->
            mutating.value = false
            if (outcome is ThreadBranchOutcome.Failed) onFeedback(outcome.message.orEmpty().ifBlank { text(R.string.b23_branch_switch_failed) })
        }
    }

    /** Forks the conversation before the message. The new thread opens with the message as its draft. */
    fun fork(item: ThreadFeedItem) {
        val open = onOpenThread ?: return
        val point = state.value.forkPoint(item.id) as? ThreadForkPoint.After ?: return
        if (!state.value.canFork || !mutating.compareAndSet(expect = false, update = true)) return
        scope.launch {
            try {
                val (result, createdId) = coreClient.forkThreadFromMessage(threadKey, point.runId)
                if (result == CoreActionResult.Accepted && !createdId.isNullOrBlank()) {
                    drafts?.mutate(createdId) { it.copy(draftText = ComposerContextDisplay.forDraft(item.body), quote = item.quote, draftRevision = it.draftRevision + 1L) }
                    open(createdId)
                } else {
                    onFeedback(actionResultFeedback(result) ?: text(R.string.b23_branch_fork_failed))
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                onFeedback(text(R.string.b23_branch_fork_failed))
            } finally {
                mutating.value = false
            }
        }
    }

    // ---- Internals ----

    /** Pages back until the active branch's own turns are loaded, or the computer has no more. */
    private suspend fun loadActiveBranch() {
        repeat(MAX_PAGES_TO_ACTIVE_BRANCH) {
            val before = coreClient.observeThread(threadKey).first() ?: return
            if (!before.hasMoreHistory || !ThreadLogFactsStore.branchesFor(scoped.threadId).isActiveBranchMissing) return
            if (coreClient.loadOlderThreadHistory(threadKey) != CoreActionResult.Accepted) return
            // Another load of the same page answers at once, so wait until a page arrived.
            withTimeoutOrNull(PAGE_TIMEOUT_MS) {
                coreClient.observeThread(threadKey).first { it == null || !it.hasMoreHistory || it.items.size != before.items.size || it.oldestSeq != before.oldestSeq }
            } ?: return
        }
    }

    private fun updateEdit(messageId: String, change: (ThreadBranchEdit) -> ThreadBranchEdit) {
        edit = edit?.let { if (it.messageId == messageId) change(it) else it }
    }

    private fun cancelJobs() {
        checkpointJob?.cancel()
        planJob?.cancel()
    }

    companion object {
        private val bySession = ConcurrentHashMap<ThreadScreenSession, ThreadBranchController>()
        private const val MAX_PAGES_TO_ACTIVE_BRANCH = 40
        private const val PAGE_TIMEOUT_MS = 10_000L

        /** The controller of [session], which it ends with. */
        fun of(session: ThreadScreenSession, create: () -> ThreadBranchController): ThreadBranchController {
            bySession[session]?.let { return it }
            return create().also { created ->
                bySession[session] = created
                session.scope.coroutineContext.job.invokeOnCompletion { bySession.remove(session) }
            }
        }

        /**
         * The checkpoint that pairs with rewinding to [parent] (web `resolveRewindCheckpointTurn`, `branchActions.ts:43-58`):
         * the thread's start for its first message, otherwise the turn before the message. Only a ready one counts.
         */
        fun readyCheckpointTurn(answer: JSONObject, parent: ThreadBranchParent): Int? {
            val list = answer.optJSONObject("diff") ?: answer
            if (list.optString("state") == "not_repository") return null
            val turns = list.optJSONArray("turns") ?: return null
            for (index in 0 until turns.length()) {
                val entry = turns.optJSONObject(index)?.takeIf { it.optString("status") == "ready" } ?: continue
                val turn = entry.optInt("turn", -1)
                val matches = when (parent) {
                    ThreadBranchParent.Start -> turn == 0
                    is ThreadBranchParent.Run -> turn > 0 && !entry.isNull("runId") && entry.optString("runId") == parent.runId
                    ThreadBranchParent.NotLoaded -> false
                }
                if (matches) return turn
            }
            return null
        }
    }
}

/** Calls the thread's computer, through the paired one when it is relayed. Read requests carry no [clientRequestId]. */
internal suspend fun callBranchHost(
    coreClient: GoatCoreClient, threadKey: String, method: String, params: JSONObject, clientRequestId: String?,
): CoreValueResult<JSONObject> {
    val rpc = coreClient as? LiveViewHostRpc ?: return CoreValueResult.Failure("This action requires a connected host.", isUnavailable = true)
    val scoped = HostScopedThreadId.parse(threadKey)
    val (transport, machine) = ThreadRequestWireParser.resolveFleetTransportAndMachine(coreClient, scoped.environmentId.ifBlank { null })
    params.put("threadId", scoped.threadId)
    machine?.let { params.put("machine", it) }
    return try {
        when (val result = rpc.performLiveViewRpc(transport, method, params, clientRequestId)) {
            is CoreValueResult.Failure -> result
            is CoreValueResult.Success -> CoreValueResult.Success(JSONObject(result.value))
        }
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Exception) {
        CoreValueResult.Failure(error.message.orEmpty())
    }
}
