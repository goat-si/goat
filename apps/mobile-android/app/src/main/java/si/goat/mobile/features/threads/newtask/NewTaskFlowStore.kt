package si.goat.mobile.features.threads.newtask

import si.goat.mobile.navigation.GoatThreadRef
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.map
import si.goat.mobile.features.threads.detail.ComposerContextWireRecord
import kotlinx.coroutines.Job
import java.util.UUID
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.models.NewTaskBranch
import si.goat.mobile.core.models.NewTaskInteractionMode
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskRuntimeMode
import si.goat.mobile.core.models.NewTaskWorkspaceMode

/** A host list the draft loads for its project: models or branches. */
sealed interface NewTaskLoad<out T> {
    data object Idle : NewTaskLoad<Nothing>
    data object Loading : NewTaskLoad<Nothing>
    data class Loaded<T>(val value: T) : NewTaskLoad<T>
    data class Failed(val message: String) : NewTaskLoad<Nothing>
}

/** What a linked prompt still has to tell the person once the draft's models are known. */
data class PendingPromptNotice(
    val hiddenCharacters: Int,
    val provider: String? = null,
    val model: String? = null,
    val pullRequestUnavailable: Int? = null,
    val modelUnavailable: Boolean = false,
) {
    /** The notice can show once no linked model is still waiting for the draft's models. */
    val isReady: Boolean get() = provider == null

    val text: String get() = promptLinkNotice(hiddenCharacters, modelUnavailable, pullRequestUnavailable)
}

/** A branch checkout of the Branch picker: running, done (the branch now selected) or refused. */
sealed interface BranchCheckout {
    val sessionToken: String? get() = null

    data class Running(val branch: String, override val sessionToken: String? = null) : BranchCheckout
    data class Done(val branch: String, override val sessionToken: String? = null) : BranchCheckout
    data class Failed(val message: String, override val sessionToken: String? = null, val creating: Boolean = false) : BranchCheckout
}

/** Opening a fleet machine for the draft (RN switchingToEnvironmentId and fleet.open): running, ready or refused. */
sealed interface FleetOpen {
    val environmentId: String

    data class Running(override val environmentId: String) : FleetOpen
    data class Done(override val environmentId: String) : FleetOpen
    data class Failed(override val environmentId: String, val title: String, val message: String) : FleetOpen
}

/** The Branch picker's host search: one query, its pages so far and the cursor for the next. */
data class BranchSearch(
    val project: NewTaskProjectRef,
    val query: String,
    val branches: List<NewTaskBranch> = emptyList(),
    val nextCursor: String? = null,
    val load: NewTaskLoad<Unit> = NewTaskLoad.Loading,
    val loadingMore: Boolean = false,
)

/**
 * One new-thread draft (RN NewTaskFlowProvider state plus its composer draft). The project lives in the draft
 * route's params, so it survives activity recreation with the route.
 */
data class NewTaskDraftState(
    val requestId: String,
    /** The draft's project, so a saved draft can be listed and reopened after the app restarts. */
    val project: NewTaskProjectRef? = null,
    val workspaceMode: NewTaskWorkspaceMode = NewTaskWorkspaceMode.LOCAL,
    val selectedBranch: String? = null,
    val worktreePath: String? = null,
    val startFromOrigin: Boolean = false,
    /** The person chose the workspace, "Start from remote" or the model; until then the draft follows the defaults. */
    val workspaceChosen: Boolean = false,
    val startFromOriginChosen: Boolean = false,
    val selectionChosen: Boolean = false,
    /** The pull request a worktree draft starts from; its head is [selectedBranch]. */
    val pullRequestReference: String? = null,
    val selection: ComposerSelection? = null,
    /** The model a draft starts with until the person picks one (RN flow.selectedModel). */
    val defaultSelection: ComposerSelection? = null,
    val unavailableModelIds: Set<String> = emptySet(),
    val turnedOffModelIds: Set<String> = emptySet(),
    /** RN flow.runtimeMode (NewTaskThreadSettings' Runtime): what the agent may do without asking. */
    val runtimeMode: NewTaskRuntimeMode = NewTaskRuntimeMode.DEFAULT,
    /** RN flow.interactionMode; resolves to default while Plan mode is off. */
    val interactionMode: NewTaskInteractionMode = NewTaskInteractionMode.DEFAULT,
    val text: String = "",
    val attachments: List<ComposerAttachment> = emptyList(),
    val nextAttachmentSeq: Int = 1,
    val submitting: Boolean = false,
    /** Pasted images that are still being read; Send waits for them. */
    val readingImages: Int = 0,
    val models: NewTaskLoad<List<ComposerModelOption>> = NewTaskLoad.Idle,
    val modelsFor: NewTaskProjectRef? = null,
    val branches: NewTaskLoad<List<NewTaskBranch>> = NewTaskLoad.Idle,
    val branchesFor: NewTaskProjectRef? = null,
    val pendingNotice: PendingPromptNotice? = null,
    val branchCheckout: BranchCheckout? = null,
    val fleetOpen: FleetOpen? = null,
    val branchSearch: BranchSearch? = null,
    /** The send's outcome, kept until the draft screen opens the thread or shows the refusal. */
    val startResult: NewTaskStartOutcome? = null,
    /** Set while the first message waits for its machine ([NewTaskOutbox]). */
    val queued: NewTaskQueuedStart? = null,
    /** Why the outbox gave the message back to the draft. */
    val deliveryError: String? = null,
    /** Set from just before a start is sent until its answer: the thread may already exist. */
    val sent: NewTaskSentStart? = null,
    /** The host's idempotency key of the start; a new one after a definite answer. */
    val startKey: String = requestId,
    /** The apps and threads mentioned in [text], sent with it. */
    val contextRecords: List<ComposerContextWireRecord> = emptyList(),
    /** RN creationMetadata.commandId: the idempotency key of this draft's relayed start. */
    val commandId: String = UUID.randomUUID().toString(),
) {
    val availableModels: List<ComposerModelOption>
        get() = (models as? NewTaskLoad.Loaded)?.value.orEmpty()

    val availableBranches: List<NewTaskBranch>
        get() = (branches as? NewTaskLoad.Loaded)?.value.orEmpty()

    /** A branch, worktree or pull request is also a choice of workspace. */
    val keepsWorkspace: Boolean
        get() = workspaceChosen || selectedBranch != null || worktreePath != null || pullRequestReference != null

    /** The branch shown and sent: the chosen one or the mode's default (RN fillNewTaskWorkspaceBranch). */
    val effectiveBranch: String? get() = effectiveNewTaskBranch(selectedBranch, workspaceMode, availableBranches)
}

/**
 * The drafts of the running app, keyed by the draft route's `requestId`. The draft screen and the pickers
 * it pushes (project, environment, branch) read and write the same entry, as RN's flow provider does;
 * [activeRequestId] is the draft the pickers serve.
 */
class NewTaskFlowStore(private val persistence: NewTaskDraftPersistence = NewTaskDraftPersistence.None) {
    private val saved = persistence.load().let { all ->
        val recent = all.takeLast(MAX_SAVED_DRAFTS)
        all.dropLast(recent.size).filter { it.first.queued != null } + recent
    }
    private var nextOrder = (saved.maxOfOrNull { it.second } ?: 0L) + 1
    private val order = saved.associateTo(HashMap()) { it.first.requestId to it.second }
    private val drafts = MutableStateFlow<Map<String, NewTaskDraftState>>(saved.associate { it.first.requestId to it.first })
    val all: StateFlow<Map<String, NewTaskDraftState>> = drafts.asStateFlow()

    var activeRequestId: String? = null

    private val holds = MutableStateFlow<Map<String, Int>>(emptyMap())

    /** Drafts a person has open, also under a picker or in a second activity; the outbox leaves them alone. */
    val openDrafts: Flow<Set<String>> = holds.map { it.keys }

    fun isOpen(requestId: String): Boolean = requestId in holds.value

    fun hold(requestId: String) = holds.update { it + (requestId to (it[requestId] ?: 0) + 1) }

    fun release(requestId: String) = holds.update {
        val left = (it[requestId] ?: 0) - 1
        if (left > 0) it + (requestId to left) else it - requestId
    }

    // Host work per draft ("models:<requestId>", ...). Not state: a job that died with its scope must not block a retry.
    private val jobs = HashMap<String, Job>()
    private var nextFleetOpenToken = 0L
    private val fleetOpenTokens = HashMap<String, Long>()

    @Synchronized
    fun beginFleetOpen(requestId: String): Long {
        val token = ++nextFleetOpenToken
        fleetOpenTokens[requestId] = token
        return token
    }

    @Synchronized
    fun completeFleetOpen(requestId: String, token: Long, outcome: FleetOpen?): Boolean {
        if (fleetOpenTokens[requestId] != token) return false
        fleetOpenTokens.remove(requestId)
        update(requestId) { it.copy(fleetOpen = outcome) }
        return true
    }

    fun invalidateFleetOpen(requestId: String) {
        val activeJob = synchronized(this) {
            fleetOpenTokens[requestId] = ++nextFleetOpenToken
            jobs.remove("fleet-open:$requestId")
        }
        activeJob?.cancel()
        if (get(requestId).fleetOpen != null) {
            update(requestId) { it.copy(fleetOpen = null) }
        }
    }

    @Synchronized
    fun track(key: String, job: Job) {
        jobs[key] = job
        job.invokeOnCompletion { synchronized(this) { if (jobs[key] === job) jobs.remove(key) } }
    }

    /** Atomically tracks [job] under [key] only if no non-completed job already holds [key]. */
    @Synchronized
    fun tryTrack(key: String, job: Job): Boolean {
        val existing = jobs[key]
        if (existing != null && !existing.isCompleted) return false
        jobs[key] = job
        job.invokeOnCompletion { synchronized(this) { if (jobs[key] === job) jobs.remove(key) } }
        return true
    }

    @Synchronized
    fun isRunning(key: String): Boolean = jobs[key]?.isActive == true

    /** Cancels and removes any tracked job under [key]. */
    fun cancelTracked(key: String): Boolean {
        val activeJob = synchronized(this) { jobs.remove(key) } ?: return false
        activeJob.cancel()
        return true
    }

    /** Atomically claims `submitting = true` for [requestId] unless already submitting or started. */
    fun claimSubmit(requestId: String): Boolean {
        var claimed = false
        drafts.update { current ->
            val previous = current[requestId] ?: NewTaskDraftState(requestId)
            if (previous.submitting || previous.startResult is NewTaskStartOutcome.Started) {
                claimed = false
                current
            } else {
                claimed = true
                current + (requestId to previous.copy(submitting = true))
            }
        }
        return claimed
    }

    fun get(requestId: String): NewTaskDraftState = drafts.value[requestId] ?: NewTaskDraftState(requestId)

    fun update(requestId: String, transform: (NewTaskDraftState) -> NewTaskDraftState): NewTaskDraftState {
        var previous = get(requestId)
        var next = previous
        drafts.update { current ->
            previous = current[requestId] ?: NewTaskDraftState(requestId)
            next = transform(previous)
            current + (requestId to next)
        }
        val content = next.persistable()
        val needsSave = content != previous.persistable() || synchronized(this) { requestId !in order }
        if (needsSave) save(content)
        return next
    }

    /** Like [update], but a draft that was discarded or sent meanwhile stays gone. */
    fun updateExisting(requestId: String, transform: (NewTaskDraftState) -> NewTaskDraftState) {
        if (requestId in drafts.value) update(requestId, transform)
    }

    /** Waits until the saved drafts are on disk. */
    fun flush() = persistence.flush()

    @Synchronized
    private fun save(content: NewTaskDraftState) {
        val requestId = content.requestId
        order[requestId] = nextOrder++
        persistence.save(content, order.getValue(requestId))
        // Only the most recent drafts are kept, in memory and on disk; a queued message is never dropped.
        val excess = order.size - MAX_SAVED_DRAFTS
        if (excess > 0) {
            order.entries.filter { drafts.value[it.key]?.queued == null }.sortedBy { it.value }.take(excess).map { it.key }.forEach { oldest ->
                order.remove(oldest)
                persistence.remove(oldest)
                drafts.update { it - oldest }
            }
        }
    }

    /** A sent draft leaves the store, like RN clearComposerDraftContent after the send. */
    fun remove(requestId: String) {
        drafts.update { it - requestId }
        synchronized(this) {
            order.remove(requestId)
            fleetOpenTokens.remove(requestId)
        }
        persistence.remove(requestId)
        if (activeRequestId == requestId) activeRequestId = null
    }

    /** A prompt link opens a new draft with its text (RN createNewTaskDraft + setComposerDraftText). */
    fun prefill(requestId: String, text: String, notice: PendingPromptNotice?) {
        update(requestId) { it.copy(text = text, pendingNotice = notice) }
    }

    /** RN setProject: the draft moves to another project and its branch and workspace start over. */
    fun resetWorkspace(requestId: String) {
        invalidateFleetOpen(requestId)
        update(requestId) {
            it.copy(
                workspaceMode = NewTaskWorkspaceMode.LOCAL,
                workspaceChosen = false,
                startFromOriginChosen = false,
                selection = it.selection.takeIf { _ -> it.selectionChosen },
                selectedBranch = null,
                worktreePath = null,
                pullRequestReference = null,
                models = NewTaskLoad.Idle,
                modelsFor = null,
                defaultSelection = null,
                unavailableModelIds = emptySet(),
                turnedOffModelIds = emptySet(),
                branches = NewTaskLoad.Idle,
                branchesFor = null,
                branchSearch = null,
                branchCheckout = null,
                fleetOpen = null,
                queued = null,
                // A start that may have happened is not forgotten by choosing a project.
                deliveryError = it.deliveryError.takeIf { _ -> it.sent != null },
                sent = it.sent?.copy(params = null),
            )
        }
    }

    /** Saved drafts with content, newest first: what lane A2's pending-drafts rows list (RN threadListV2 pending drafts). */
    fun pendingDrafts(): List<NewTaskDraftState> {
        val snapshotOrder = synchronized(this) { HashMap(order) }
        return drafts.value.values
            .filter { it.startResult !is NewTaskStartOutcome.Started && (it.text.isNotBlank() || it.attachments.isNotEmpty()) }
            .sortedByDescending { snapshotOrder[it.requestId] ?: 0L }
    }

    companion object {
        /** Like the thread drafts' LRU bound (ThreadDraftStore maxEntries). */
        const val MAX_SAVED_DRAFTS = 32
    }
}

/** The composer selection a model option starts with: its default effort, else the first, and no speed of its own. */
fun ComposerModelOption.defaultSelection(): ComposerSelection {
    val fallback = ComposerSelection()
    return ComposerSelection(
        modelId = id,
        modelLabel = label,
        effort = defaultEffort ?: efforts.firstOrNull() ?: fallback.effort,
        mode = restingMode() ?: fallback.mode,
        providerInstanceId = providerInstanceId,
    )
}

/**
 * RN resolvePromptLinkModelSelection: the linked provider's model (the named one, else its first). [exact]
 * is false when the provider or the named model is missing or cannot run; the notice then says the default is used.
 */
data class LinkedModelResolution(val selection: ComposerSelection?, val exact: Boolean)

fun resolveLinkedModel(models: List<ComposerModelOption>, provider: String, model: String?): LinkedModelResolution {
    val candidates = models.filter { it.provider.equals(provider, ignoreCase = true) && !it.isUnavailable }
    if (candidates.isEmpty()) return LinkedModelResolution(null, exact = false)
    val named = model?.let { wanted ->
        candidates.firstOrNull { it.id.equals(wanted, ignoreCase = true) || it.label.equals(wanted, ignoreCase = true) }
    }
    return when {
        named != null -> LinkedModelResolution(named.defaultSelection(), exact = true)
        model == null -> LinkedModelResolution(candidates.first().defaultSelection(), exact = true)
        else -> LinkedModelResolution(candidates.first().defaultSelection(), exact = false)
    }
}

/** How a send ended: the new thread, a refusal to show, or nothing to do (blocked or empty). */
sealed interface NewTaskStartOutcome {
    data class Started(val thread: GoatThreadRef) : NewTaskStartOutcome
    /** [retry] when the machine was unreachable or an upload failed: the same start may work later. */
    data class Refused(val title: String, val message: String, val retry: Boolean = false, val uploadFailed: Boolean = false) : NewTaskStartOutcome

    /** The machine is offline: the message waits in the outbox. */
    data object Queued : NewTaskStartOutcome
    data object Ignored : NewTaskStartOutcome
}

/** Shown when a start was sent, its answer never came and the machine may no longer recognise a repeat. */
internal const val MAYBE_STARTED = "This task may already have started. Check Threads before you send it again."

/** Whether the start is on its way to the machine and can no longer be stopped. */
internal val NewTaskDraftState.isBeingSent: Boolean get() = submitting && sent != null

internal fun NewTaskDraftState.withoutPendingStart() = copy(sent = null, startKey = UUID.randomUUID().toString())
