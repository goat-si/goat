package si.goat.mobile.features.threads.newtask

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import java.util.UUID
import kotlinx.coroutines.launch
import si.goat.mobile.core.auth.NEW_TASK_UPLOAD_FAILED
import si.goat.mobile.core.auth.NewTaskContextRecordsBridge
import si.goat.mobile.features.threads.detail.ComposerContextWire
import si.goat.mobile.features.threads.detail.ComposerContextWireRecord
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskBranch
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskFleetMachine
import si.goat.mobile.core.models.NewTaskFleetStartRequest
import si.goat.mobile.core.models.NewTaskFleetStartResult
import si.goat.mobile.core.models.NewTaskInteractionMode
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskRuntimeMode
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.core.models.resolveNewTaskInteractionMode
import si.goat.mobile.features.threads.detail.ThreadRequestWireParser
import si.goat.mobile.features.threads.detail.cancelWorktreeSetupRpc
import si.goat.mobile.navigation.GoatThreadRef

/** RN `PROVIDER_SEND_TURN_MAX_ATTACHMENTS` (packages/contracts/src/chatAttachment.ts:14). */
const val NEW_TASK_MAX_ATTACHMENTS = 100

/** The draft's host work (RN new-task-flow-provider.tsx): models, branches, checkout and the start. */
class NewTaskDraftController(
    private val coreClient: GoatCoreClient,
    private val store: NewTaskFlowStore,
    private val scope: CoroutineScope,
    private val clockMs: () -> Long = System::currentTimeMillis,
    /** Makes every file of a draft this app's own before its message is queued; the name of one that cannot be read, or null. */
    private val keepFiles: suspend (requestId: String) -> String? = { null },
) {
    fun addContextRecord(requestId: String, record: ComposerContextWireRecord) {
        store.update(requestId) { draft ->
            val others = draft.contextRecords.filterNot { it.mentionId == record.mentionId }
            draft.copy(contextRecords = (others + record).takeLast(ComposerContextWire.MAX_RECORDS))
        }
    }

    /**
     * A change by the person: a queued message goes back to being a draft until it is sent again. A start whose answer
     * is still missing keeps its key and its warning, so the host can say that the earlier version did start.
     */
    private fun edit(requestId: String, transform: (NewTaskDraftState) -> NewTaskDraftState) {
        store.update(requestId) { before ->
            val after = transform(before)
            if (after == before) before
            else after.copy(queued = null, sent = after.sent?.copy(params = null), deliveryError = after.deliveryError.takeIf { after.sent != null })
        }
    }

    fun setInteractionMode(requestId: String, mode: NewTaskInteractionMode) {
        edit(requestId) { it.copy(interactionMode = mode) }
    }
    /**
     * Loads the models and branches of [project] (RN loadBranches on project change). A load already running or
     * done for this project is kept; an idle, failed or abandoned one (its scope ended) is requested again.
     */
    fun ensureLoaded(requestId: String, project: NewTaskProject) {
        applyDefaults(requestId, project)
        val state = store.get(requestId)
        if (!isSettled(state.modelsFor, state.models, project, modelsKey(requestId))) loadModels(requestId, project.ref) else refreshModels(requestId, project.ref)
        if (project.isGitRepo && !isSettled(state.branchesFor, state.branches, project, branchesKey(requestId))) {
            loadBranches(requestId, project.ref)
        }
    }

    /**
     * Gives the draft its project's workspace and its machine's "Start from remote" (web defaultWorkspaceForProject,
     * newThreadDraft.ts:204-215) until the person chooses. A message that was queued or sent stays as it is.
     */
    fun applyDefaults(requestId: String, project: NewTaskProject) {
        val machine = coreClient.newTaskCatalog.value.environment(project.environmentId)
        store.update(requestId) {
            if (it.queued != null || it.sent?.params != null || it.submitting || it.startResult != null) return@update it
            val worktree = project.isGitRepo && project.defaultWorkspaceMode == NewTaskWorkspaceMode.WORKTREE
            it.copy(
                workspaceMode = if (it.keepsWorkspace) it.workspaceMode else if (worktree) NewTaskWorkspaceMode.WORKTREE else NewTaskWorkspaceMode.LOCAL,
                // A computer that has not said starts new worktrees from the remote, as the setting's own default.
                startFromOrigin = if (it.startFromOriginChosen || it.pullRequestReference != null) it.startFromOrigin else machine?.worktreesStartFromRemote ?: true,
            )
        }
    }

    private fun isSettled(loadedFor: NewTaskProjectRef?, load: NewTaskLoad<*>, project: NewTaskProject, key: String): Boolean =
        loadedFor == project.ref && ((load is NewTaskLoad.Loaded && load.value != emptyList<Any>()) || (load is NewTaskLoad.Loading && store.isRunning(key)))

    /** Reads the models again behind the ones shown: someone may have signed in or out on the computer while the draft is open. */
    private fun refreshModels(requestId: String, ref: NewTaskProjectRef) {
        if (store.get(requestId).models !is NewTaskLoad.Loaded) return
        scope.launch {
            val catalog = (coreClient.loadNewTaskModels(ref.environmentId, ref.projectId) as? CoreValueResult.Success)?.value ?: return@launch
            store.updateExisting(requestId) {
                val shown = (it.models as? NewTaskLoad.Loaded)?.value
                if (it.modelsFor != ref || shown == null || catalog.models.isEmpty() || catalog.models == shown || it.submitting) it else it.withModels(catalog)
            }
        }
    }

    fun loadModels(requestId: String, ref: NewTaskProjectRef): Job {
        store.update(requestId) {
            if (it.modelsFor != ref) {
                it.copy(
                    models = NewTaskLoad.Loading,
                    modelsFor = ref,
                    defaultSelection = null,
                    unavailableModelIds = emptySet(),
                    turnedOffModelIds = emptySet(),
                )
            } else {
                it.copy(models = NewTaskLoad.Loading, modelsFor = ref)
            }
        }
        val job = scope.launch {
            val result = coreClient.loadNewTaskModels(ref.environmentId, ref.projectId)
            store.updateExisting(requestId) { state ->
                if (state.modelsFor != ref) return@updateExisting state
                when (result) {
                    is CoreValueResult.Failure -> {
                        val notice = state.pendingNotice
                        state.copy(
                            models = NewTaskLoad.Failed(result.message),
                            pendingNotice = notice?.copy(provider = null, model = null, modelUnavailable = notice.provider != null),
                        )
                    }
                    is CoreValueResult.Success -> state.withModels(result.value)
                }
            }
        }
        store.track(modelsKey(requestId), job)
        return job
    }

    fun loadBranches(requestId: String, ref: NewTaskProjectRef) {
        store.update(requestId) { it.copy(branches = NewTaskLoad.Loading, branchesFor = ref) }
        store.track(branchesKey(requestId), scope.launch {
            val result = coreClient.loadNewTaskBranches(ref.environmentId, ref.projectId, query = "")
            store.updateExisting(requestId) { state ->
                if (state.branchesFor != ref) return@updateExisting state
                when (result) {
                    is CoreValueResult.Failure -> state.copy(branches = NewTaskLoad.Failed(result.message))
                    is CoreValueResult.Success -> state.copy(branches = NewTaskLoad.Loaded(result.value.branches.distinctBy { it.isRemote to it.name }))
                }
            }
        })
    }

    /** RN usePaginatedBranches with a query: the host searches; an answer for an older query is dropped. */
    fun searchBranches(requestId: String, ref: NewTaskProjectRef, rawQuery: String) {
        val search = BranchSearch(ref, branchSearchQuery(rawQuery))
        store.update(requestId) { it.copy(branchSearch = search) }
        store.track("branchSearch:$requestId", scope.launch { loadBranchPage(requestId, search, cursor = null) })
    }

    /** RN loadNext: the next page of the current search, one at a time, until the cursor runs out. */
    fun loadMoreBranches(requestId: String, ref: NewTaskProjectRef) {
        val search = store.get(requestId).branchSearch ?: return
        val cursor = search.nextCursor ?: return
        if (search.project != ref || search.loadingMore || search.load !is NewTaskLoad.Loaded) return
        store.update(requestId) { it.copy(branchSearch = search.copy(loadingMore = true)) }
        store.track("branchMore:$requestId", scope.launch { loadBranchPage(requestId, search, cursor) })
    }

    private suspend fun loadBranchPage(requestId: String, search: BranchSearch, cursor: String?) {
        val result = coreClient.loadNewTaskBranches(search.project.environmentId, search.project.projectId, search.query, cursor)
        store.update(requestId) { state ->
            val current = state.branchSearch
            if (current == null || current.query != search.query || current.project != search.project) return@update state
            state.copy(
                branchSearch = when (result) {
                    is CoreValueResult.Failure -> current.copy(load = NewTaskLoad.Failed(result.message), loadingMore = false)
                    is CoreValueResult.Success -> current.copy(
                        // The host counts pages over a list sorted by the newest commit, so a commit in between repeats a branch.
                        branches = (if (cursor == null) result.value.branches else current.branches + result.value.branches).distinctBy { it.isRemote to it.name },
                        nextCursor = result.value.nextCursor,
                        load = NewTaskLoad.Loaded(Unit),
                        loadingMore = false,
                    )
                },
            )
        }
    }

    private fun modelsKey(requestId: String) = "models:$requestId"

    private fun branchesKey(requestId: String) = "branches:$requestId"

    /** RN setWorkspaceMode (new-task-flow-provider.tsx): Local follows the current checkout; a worktree keeps the branch. */
    fun setWorkspaceMode(requestId: String, mode: NewTaskWorkspaceMode) {
        edit(requestId) {
            if (mode == NewTaskWorkspaceMode.LOCAL) {
                it.copy(workspaceMode = mode, workspaceChosen = true, selectedBranch = null, worktreePath = null, pullRequestReference = null)
            } else {
                it.copy(workspaceMode = mode, workspaceChosen = true)
            }
        }
    }

    fun setStartFromOrigin(requestId: String, value: Boolean) {
        edit(requestId) { it.copy(startFromOrigin = value, startFromOriginChosen = true) }
    }

    fun setText(requestId: String, text: String) {
        edit(requestId) { it.copy(text = text) }
    }

    fun setSelection(requestId: String, selection: ComposerSelection) {
        edit(requestId) {
            // The pickers send the whole selection, also when only the runtime mode changed.
            val sameModel = it.selection?.copy(runtimeMode = selection.runtimeMode) == selection
            it.copy(selection = selection, selectionChosen = it.selectionChosen || !sameModel)
        }
    }

    /** RN flow.setRuntimeMode (NewTaskThreadSettings' Runtime menu). */
    fun setRuntimeMode(requestId: String, mode: NewTaskRuntimeMode) {
        edit(requestId) { it.copy(runtimeMode = mode) }
    }

    /** Appends validated attachments up to [NEW_TASK_MAX_ATTACHMENTS]; returns the rejected overflow count. */
    fun addAttachments(requestId: String, added: List<ComposerAttachment>): Int {
        if (added.isEmpty()) return 0
        var rejected = 0
        edit(requestId) { state ->
            val remaining = (NEW_TASK_MAX_ATTACHMENTS - state.attachments.size).coerceAtLeast(0)
            val accepted = added.take(remaining)
            rejected = (added.size - accepted.size).coerceAtLeast(0)
            if (accepted.isEmpty()) return@edit state
            val existingIds = state.attachments.mapTo(HashSet()) { it.id }
            var seq = state.nextAttachmentSeq
            val normalized = accepted.map { item ->
                var uniqueId = item.id
                while (uniqueId.isBlank() || uniqueId in existingIds) {
                    uniqueId = "att-${seq++}"
                }
                existingIds += uniqueId
                item.copy(id = uniqueId)
            }
            state.copy(
                attachments = state.attachments + normalized,
                nextAttachmentSeq = seq,
            )
        }
        return rejected
    }

    /**
     * Adds the images [read] returns. Reading and shrinking them runs off the main thread and in the flow's scope, so turning
     * the phone does not lose them; Send waits. [onAdded] gets how many were read and how many did not fit.
     */
    fun addPastedImages(requestId: String, read: () -> List<ComposerAttachment>, onAdded: (images: Int, overflow: Int) -> Unit) {
        store.update(requestId) { it.copy(readingImages = it.readingImages + 1) }
        scope.launch {
            try {
                val images = withContext(Dispatchers.IO) { read() }
                if (requestId !in store.all.value) return@launch
                onAdded(images.size, addAttachments(requestId, images))
            } finally {
                store.updateExisting(requestId) { it.copy(readingImages = (it.readingImages - 1).coerceAtLeast(0)) }
            }
        }
    }

    fun removeAttachment(requestId: String, attachmentId: String) {
        val previous = store.get(requestId)
        val removed = previous.attachments.firstOrNull { it.id == attachmentId }
        edit(requestId) { state -> state.copy(attachments = state.attachments.filterNot { it.id == attachmentId }) }
        if (removed != null) {
            val envId = previous.project?.environmentId
            scope.launch {
                ThreadRequestWireParser.deleteAttachmentUploadBestEffort(coreClient, envId, removed)
            }
        }
    }

    /**
     * PR `#6872` (`#6592`): deletes uploaded draft attachments before removing the discarded draft. A start that is on
     * its way to the machine can no longer be stopped, so its draft stays until the answer.
     */
    fun discardDraft(requestId: String) {
        val draft = store.get(requestId)
        if (draft.isBeingSent) return
        store.cancelTracked(sendKey(requestId))
        val envId = draft.project?.environmentId
        val attachments = draft.attachments
        NewTaskContextRecordsBridge.remove(draft.startKey)
        NewTaskContextRecordsBridge.remove(draft.commandId)
        store.remove(requestId)
        if (attachments.isNotEmpty()) {
            scope.launch {
                attachments.forEach { attachment ->
                    ThreadRequestWireParser.deleteAttachmentUploadBestEffort(coreClient, envId, attachment)
                }
            }
        }
    }

    /**
     * Cancels an in-progress worktree setup for this draft: cancels any active tracked `send` job
     * in [NewTaskFlowStore], clears `submitting`, and dispatches `cancelWorktreeSetupRpc` when a
     * thread id is known.
     */
    fun cancelWorktreeSetup(requestId: String, threadId: String? = null) {
        store.cancelTracked(sendKey(requestId))
        val draft = store.get(requestId)
        val targetThreadId = threadId?.trim()?.takeIf { it.isNotEmpty() }
            ?: (draft.startResult as? NewTaskStartOutcome.Started)?.thread?.threadId
        store.update(requestId) {
            it.copy(submitting = false, queued = null, deliveryError = if (it.sent != null) MAYBE_STARTED else it.deliveryError)
        }
        val envId = draft.project?.environmentId
        if (!targetThreadId.isNullOrBlank()) {
            scope.launch { cancelWorktreeSetupRpc(coreClient, envId, targetThreadId) }
        }
    }

    fun consumeNotice(requestId: String) {
        store.updateExisting(requestId) { it.copy(pendingNotice = null) }
    }

    /**
     * RN NewTaskBranchPickerRouteScreen.selectBranch: a local draft checks the branch out first; a failure
     * keeps the old branch and returns the message for "Could not switch branch".
     */
    suspend fun selectBranch(requestId: String, project: NewTaskProject, branch: NewTaskBranch): String? {
        val mode = store.get(requestId).workspaceMode
        val checksOut = shouldCheckoutNewTaskBranch(branch, mode)
        val chosen = if (checksOut) {
            when (val result = coreClient.checkoutNewTaskBranch(project.environmentId, project.id, branch.name)) {
                is CoreValueResult.Failure -> return result.message.ifBlank { "The branch could not be checked out." }
                is CoreValueResult.Success -> result.value
            }
        } else {
            branch
        }
        edit(requestId) {
            it.copy(
                selectedBranch = chosen.name,
                pullRequestReference = null,
                worktreePath = newTaskBranchWorktreePath(mode, project.workspaceRoot, chosen.worktreePath),
            )
        }
        if (checksOut) reloadBranches(requestId, project)
        return null
    }

    /** Creates [name] from the draft's own checkout and switches to it; a refusal keeps the old branch. */
    private suspend fun createAndSelect(requestId: String, project: NewTaskProject, name: String): String? {
        val folder = store.get(requestId).worktreePath ?: project.workspaceRoot
        val created = when (val result = createNewTaskBranch(coreClient, project.environmentId, folder, name)) {
            is CoreValueResult.Failure -> return result.message.ifBlank { "The branch could not be created." }
            is CoreValueResult.Success -> result.value
        }
        edit(requestId) { it.copy(selectedBranch = created.name, pullRequestReference = null) }
        reloadBranches(requestId, project)
        return null
    }

    /** The computer is on another branch now, so what was listed before is old. */
    private fun reloadBranches(requestId: String, project: NewTaskProject) {
        store.updateExisting(requestId) { it.copy(branchSearch = null) }
        loadBranches(requestId, project.ref)
    }

    /** Whether a checkout started by [checkoutBranch] is still running. */
    fun isCheckingOut(requestId: String): Boolean =
        store.get(requestId).branchCheckout is BranchCheckout.Running && store.isRunning(checkoutKey(requestId))

    /**
     * Starts [selectBranch] in the flow's scope, so leaving the picker cannot cancel it after Git changed
     * (RN guards removal and saves the result, NewTaskContextPickerScreens.tsx:419-463). The outcome lands in
     * [NewTaskDraftState.branchCheckout]; a second request while one runs is ignored.
     */
    fun checkoutBranch(requestId: String, project: NewTaskProject, branch: NewTaskBranch, sessionToken: String? = null) =
        runCheckout(requestId, branch.name, sessionToken, creating = false) { selectBranch(requestId, project, branch) }

    /** Creates a branch as [checkoutBranch] checks one out: one at a time, and leaving the picker does not stop it. */
    fun createBranch(requestId: String, project: NewTaskProject, name: String, sessionToken: String? = null) =
        runCheckout(requestId, name, sessionToken, creating = true) { createAndSelect(requestId, project, name) }

    private fun runCheckout(requestId: String, branch: String, sessionToken: String?, creating: Boolean, work: suspend () -> String?) {
        if (isCheckingOut(requestId)) return
        store.update(requestId) { it.copy(branchCheckout = BranchCheckout.Running(branch, sessionToken)) }
        store.track(checkoutKey(requestId), scope.launch {
            val error = work()
            store.update(requestId) {
                it.copy(
                    branchCheckout = if (error == null) {
                        BranchCheckout.Done(it.selectedBranch ?: branch, sessionToken)
                    } else {
                        BranchCheckout.Failed(error, sessionToken, creating)
                    },
                )
            }
        })
    }

    fun consumeCheckout(requestId: String) {
        store.update(requestId) { it.copy(branchCheckout = null) }
    }

    /** Whether [openFleetMachine] is still loading a machine. */
    fun isOpeningFleetMachine(requestId: String): Boolean =
        store.get(requestId).fleetOpen is FleetOpen.Running && store.isRunning(fleetOpenKey(requestId))

    /**
     * RN fleet.open (use-new-task-fleet.ts:133-163): loads [machine]'s projects and models through its relaying host
     * before the draft moves there. The outcome lands in [NewTaskDraftState.fleetOpen]; a refusal names the machine.
     */
    fun openFleetMachine(requestId: String, machine: si.goat.mobile.core.models.NewTaskEnvironment) {
        val fleet = machine.fleet ?: return
        if (isOpeningFleetMachine(requestId) || !fleet.status.selectable) return
        val token = store.beginFleetOpen(requestId)
        store.update(requestId) { it.copy(fleetOpen = FleetOpen.Running(machine.environmentId)) }
        store.track(fleetOpenKey(requestId), scope.launch {
            var completed = false
            try {
                val outcome = when (val result = coreClient.openNewTaskFleetMachine(fleet.transportEnvironmentId, machine.environmentId)) {
                    is CoreValueResult.Success -> FleetOpen.Done(machine.environmentId)
                    is CoreValueResult.Failure -> FleetOpen.Failed(
                        machine.environmentId,
                        "Could not open ${machine.label}",
                        result.message.trim().ifEmpty { "${machine.label} did not answer. Try again." },
                    )
                }
                completed = true
                store.completeFleetOpen(requestId, token, outcome)
            } finally {
                if (!completed) store.completeFleetOpen(requestId, token, null)
            }
        })
    }

    /** RN cancelPendingSwitch: abandons any in-flight fleet open so its late result is ignored. */
    fun cancelFleetOpen(requestId: String) {
        store.invalidateFleetOpen(requestId)
    }

    fun consumeFleetOpen(requestId: String) {
        store.update(requestId) { it.copy(fleetOpen = null) }
    }

    /** RN onReconnectEnvironment for one paired machine (the Environment picker's Reconnect now). */
    fun reconnect(environmentId: String) {
        scope.launch { coreClient.reconnectNewTaskEnvironment(environmentId) }
    }

    private fun fleetOpenKey(requestId: String) = "fleet-open:$requestId"

    /** Whether a send started by [send] or [start] is still running. */
    fun isSending(requestId: String): Boolean = store.isRunning(sendKey(requestId)) || store.get(requestId).submitting

    /** Starts [start] in the flow's scope; the outcome lands in [NewTaskDraftState.startResult]. */
    fun send(requestId: String, project: NewTaskProject) {
        val current = store.get(requestId)
        if (current.startResult is NewTaskStartOutcome.Started || isSending(requestId)) return
        val job = scope.launch(start = CoroutineStart.LAZY) {
            val outcome = start(requestId, project)
            // A refusal before the request (model, attachments) is shown the same way as a host refusal.
            if (outcome is NewTaskStartOutcome.Refused) store.update(requestId) { it.copy(startResult = outcome) }
        }
        if (store.tryTrack(sendKey(requestId), job)) {
            job.start()
        } else {
            job.cancel()
        }
    }

    /** One attempt to start a queued draft on its connected machine ([NewTaskOutbox]); discarding the draft cancels it. */
    internal suspend fun deliverQueued(requestId: String): QueuedDelivery {
        var result = QueuedDelivery.RETRY
        val job = scope.launch(start = CoroutineStart.LAZY) { result = deliver(requestId) }
        if (store.tryTrack(sendKey(requestId), job)) job.join() else job.cancel()
        return result
    }

    private suspend fun deliver(requestId: String): QueuedDelivery {
        val draft = store.all.value[requestId]
        val queued = draft?.queued ?: return QueuedDelivery.FINISHED
        if (draft.startResult is NewTaskStartOutcome.Started) {
            finishStart(requestId)
            return QueuedDelivery.FINISHED
        }
        val project = draft.project?.let { resolveDraftProject(coreClient.newTaskCatalog.value, it) } ?: return QueuedDelivery.RETRY
        if (draft.sent?.isRepeatable(clockMs()) == false) return giveBack(requestId, MAYBE_STARTED)
        if (draft.sent?.params == null) {
            loadModels(requestId, project.ref).join()
            val models = store.get(requestId).availableModels
            if (models.isEmpty()) return QueuedDelivery.RETRY
            // Never another account's model of the same name, nor the project's own: the person chose this one.
            val chosen = draft.selection?.takeIf { it.modelId == queued.modelId } ?: ComposerSelection(queued.modelId)
            if (chosen.optionIn(models) == null) {
                return giveBack(requestId, "The chosen model is no longer available. Choose another one and send again.")
            }
        }
        // The person may have opened or edited the draft while the models loaded.
        val current = store.all.value[requestId]?.queued ?: return QueuedDelivery.FINISHED
        if (current != queued || store.isOpen(requestId)) return QueuedDelivery.RETRY
        return when (val outcome = start(requestId, project, automatic = true)) {
            is NewTaskStartOutcome.Started -> {
                // The open draft screen shows the thread itself; otherwise the draft is done.
                if (!store.isOpen(requestId)) finishStart(requestId)
                QueuedDelivery.FINISHED
            }
            NewTaskStartOutcome.Queued -> QueuedDelivery.RETRY
            NewTaskStartOutcome.Ignored ->
                if (store.get(requestId).submitting) QueuedDelivery.RETRY
                else giveBack(requestId, "This task needs another look. Open it and send again.")
            is NewTaskStartOutcome.Refused -> {
                val failedUploads = queued.failedUploads + if (outcome.uploadFailed) 1 else 0
                if (!outcome.retry || failedUploads >= MAX_QUEUED_UPLOAD_ATTEMPTS) return giveBack(requestId, outcome.message)
                store.updateExisting(requestId) { it.copy(queued = it.queued?.copy(failedUploads = failedUploads)) }
                QueuedDelivery.RETRY
            }
        }
    }

    private fun giveBack(requestId: String, reason: String): QueuedDelivery {
        store.updateExisting(requestId) { it.copy(queued = null, selectionChosen = true, startResult = null, deliveryError = reason) }
        return QueuedDelivery.FINISHED
    }

    /** The thread is open: the draft is done (RN clearComposerDraftContent after the send). */
    fun finishStart(requestId: String) {
        NewTaskContextRecordsBridge.remove(store.get(requestId).startKey)
        store.remove(requestId)
    }

    fun consumeStartResult(requestId: String) {
        store.updateExisting(requestId) { it.copy(startResult = null) }
    }

    private fun checkoutKey(requestId: String) = "checkout:$requestId"

    private fun sendKey(requestId: String) = "send:$requestId"

    /**
     * RN handleStart (NewTaskDraftScreen.tsx:780-960): checks what RN checks, in its order, then sends the first
     * message, which creates the thread. A refusal RN shows comes back as [NewTaskStartOutcome.Refused]; a silent
     * one as [NewTaskStartOutcome.Ignored]. Either way no request is made. [automatic] is the outbox: its result is not
     * shown on the draft screen.
     */
    suspend fun start(requestId: String, project: NewTaskProject, automatic: Boolean = false): NewTaskStartOutcome {
        // Sending again after the host forgot the earlier start is the person's decision, and a new request.
        if (!automatic && store.get(requestId).sent?.isRepeatable(clockMs()) == false) {
            store.updateExisting(requestId) { it.withoutPendingStart() }
        }
        val state = store.get(requestId)
        val catalog = coreClient.newTaskCatalog.value
        val environment = catalog.environment(project.environmentId)
        // A fleet machine's draft talks to the paired host that relays it: that host's connection and scopes apply.
        val connection = catalog.connectionOf(environment)
        val connected = connection?.phase == NewTaskConnectionPhase.CONNECTED
        // RN: a connected machine this device may not operate sends nothing.
        if (connected && connection?.canOperate == false) return NewTaskStartOutcome.Ignored
        // A start whose answer was lost is repeated as it was sent; nothing about it is checked or chosen again.
        if (state.sent?.params != null && connected && environment?.fleet == null) {
            if (state.startResult is NewTaskStartOutcome.Started || !store.claimSubmit(requestId)) return NewTaskStartOutcome.Ignored
            return startOnPairedMachine(requestId, project, state, state.selection ?: ComposerSelection(), state.effectiveBranch, automatic)
        }
        // RN resolveSelectableModelSelection: resolve only against the current project's loaded models.
        val deferred = connection != null && isNewTaskDeliveryDeferred(environment?.fleet != null, connected)
        val selection = state.resolveSendSelection(project.ref, deferred) ?: return NewTaskStartOutcome.Ignored
        val text = state.text.trim()
        val branch = state.effectiveBranch.takeIf { project.isGitRepo }
        if (state.submitting || state.startResult is NewTaskStartOutcome.Started || (text.isEmpty() && state.attachments.isEmpty())) {
            return NewTaskStartOutcome.Ignored
        }
        if (newTaskSetupBlockReason(false, state.workspaceMode, branch, project.isGitRepo) != null) {
            return NewTaskStartOutcome.Ignored
        }
        if (connected && selection.modelId in state.turnedOffModelIds) {
            return NewTaskStartOutcome.Refused("Model turned off for this project", "Turn it back on from web or desktop, or choose another model.")
        }
        if (connected && selection.modelId in state.unavailableModelIds) {
            return NewTaskStartOutcome.Refused("Antigravity model unavailable", "Set up Antigravity on web or desktop, or choose another model.")
        }
        selection.optionIn(state.availableModels)?.takeIf { connected && it.isUnavailable }?.let { return blockedModelRefusal(it) }
        // RN PROVIDER_SEND_TURN_MAX_ATTACHMENTS: block a turn the server would reject.
        if (state.attachments.size > NEW_TASK_MAX_ATTACHMENTS) {
            return NewTaskStartOutcome.Refused("Too many attachments", "Remove attachments until there are at most $NEW_TASK_MAX_ATTACHMENTS.")
        }
        if (deferred) {
            if (automatic) return NewTaskStartOutcome.Queued
            if (!store.claimSubmit(requestId)) return NewTaskStartOutcome.Ignored
            val lost = try {
                keepFiles(requestId)
            } finally {
                store.updateExisting(requestId) { it.copy(submitting = false) }
            }
            if (lost != null) return NewTaskStartOutcome.Refused("Attachment not available", "“$lost” can no longer be read. Remove it and add it again.")
            store.updateExisting(requestId) {
                it.copy(
                    selection = selection,
                    // The task waits as it was shown, whatever the defaults are when it is sent.
                    workspaceChosen = true,
                    startFromOriginChosen = true,
                    selectionChosen = true,
                    // The branch list is gone after a restart, so a worktree keeps the base it was queued with.
                    selectedBranch = if (it.workspaceMode == NewTaskWorkspaceMode.WORKTREE) branch else it.selectedBranch,
                    queued = NewTaskQueuedStart(clockMs(), selection.modelId),
                    deliveryError = null,
                    startResult = NewTaskStartOutcome.Queued,
                )
            }
            // Not awaited: this draft's send must be over before the outbox can take it when the machine returns right now.
            scope.launch(Dispatchers.IO) { store.flush() }
            return NewTaskStartOutcome.Queued
        }
        if (!store.claimSubmit(requestId)) return NewTaskStartOutcome.Ignored
        return try {
            val fleet = environment?.fleet
            if (fleet != null) {
                // PR #6872 (#6591): fleet drafts start immediately on the target machine and NEVER defer to local outbox.
                if (!connected || !fleet.status.selectable) {
                    val refused = NewTaskStartOutcome.Refused(
                        "Could not start the thread on ${environment.label}",
                        "Reconnect to start a thread on ${environment.label}.",
                    )
                    store.update(requestId) { it.copy(submitting = false, startResult = refused) }
                    return refused
                }
                startOnFleetMachine(requestId, project, environment.label, fleet, selection, text, branch)
            } else {
                startOnPairedMachine(requestId, project, state, selection, branch, automatic)
            }
        } finally {
            store.updateExisting(requestId) { it.copy(submitting = false) }
        }
    }

    /** Sends the start to a paired machine; the caller holds the draft's submit claim, which ends here. */
    private suspend fun startOnPairedMachine(
        requestId: String,
        project: NewTaskProject,
        state: NewTaskDraftState,
        selection: ComposerSelection,
        branch: String?,
        automatic: Boolean,
    ): NewTaskStartOutcome = try {
        if (state.contextRecords.isNotEmpty() && state.sent?.params == null) {
            NewTaskContextRecordsBridge.stage(state.startKey, state.contextRecords)
        }
        var wasSent = false
        val journal = NewTaskStartJournal(state.sent?.params) { params ->
            store.updateExisting(requestId) { it.copy(sent = NewTaskSentStart(state.sent?.atMs ?: clockMs(), params)) }
            withContext(Dispatchers.IO) { store.flush() }
            wasSent = true
        }
        val result = withContext(journal) {
            coreClient.startNewTask(
                NewTaskStartRequest(
                    requestId = state.startKey,
                    environmentId = project.environmentId,
                    projectId = project.id,
                    workspaceRoot = project.workspaceRoot,
                    workspaceMode = state.workspaceMode,
                    branch = branch,
                    worktreePath = state.worktreePath,
                    startFromOrigin = state.startFromOrigin,
                    pullRequestReference = state.pullRequestReference.takeIf { state.workspaceMode == NewTaskWorkspaceMode.WORKTREE },
                    selection = selection,
                    text = state.text.trim(),
                    attachments = state.attachments,
                    runtimeMode = state.runtimeMode,
                    interactionMode = resolveNewTaskInteractionMode(state.interactionMode),
                ),
            )
        }
        when (result) {
            is CoreValueResult.Failure -> {
                // Only the host's code arrives here, not its reason. An edited request under the key of one that was sent
                // before conflicts because the host knows the earlier one, started or refused; an exact repeat never does.
                val alreadyStarted = result.errorCode == "conflict" && state.sent != null && state.sent.params == null
                val unknown = result.errorCode == "unknown_outcome" && (wasSent || state.sent != null)
                val refused = NewTaskStartOutcome.Refused(
                    if (alreadyStarted) "Task may have started" else "Could not queue task",
                    when {
                        unknown -> MAYBE_STARTED
                        alreadyStarted -> "An earlier version of this task may already have started. Check Threads before sending again."
                        else -> result.message.ifBlank { "The task could not be saved to the outbox." }
                    },
                    retry = !alreadyStarted && (result.isUnavailable || result.errorCode == NEW_TASK_UPLOAD_FAILED),
                    uploadFailed = result.errorCode == NEW_TASK_UPLOAD_FAILED,
                )
                store.updateExisting(requestId) {
                    // A definite answer ends this request; the next send is a new one.
                    val next = if (alreadyStarted || (wasSent && !refused.retry && !unknown)) it.withoutPendingStart() else it
                    // After a final answer to the person's own send, the outbox must not send the task later.
                    val queued = next.queued.takeIf { automatic || refused.retry }
                    next.copy(submitting = false, queued = queued, startResult = refused.takeUnless { automatic })
                }
                refused
            }
            is CoreValueResult.Success -> {
                val started = NewTaskStartOutcome.Started(GoatThreadRef(result.value.environmentId, result.value.threadId))
                store.updateExisting(requestId) {
                    it.withoutPendingStart().copy(submitting = false, startResult = started, queued = null, deliveryError = null)
                }
                coreClient.rememberNewTaskExecutionMachine(project.environmentId, project.environmentId)
                started
            }
        }
    } finally {
        store.updateExisting(requestId) { it.copy(submitting = false) }
    }

    /**
     * RN startOnFleetMachine (NewTaskDraftScreen.tsx:938-989): the draft's attachments are uploaded to the relaying
     * host first, then the thread starts there. Nothing is queued: a refusal keeps the draft and says which machine.
     */
    private suspend fun startOnFleetMachine(
        requestId: String,
        project: NewTaskProject,
        machineLabel: String,
        fleet: NewTaskFleetMachine,
        selection: ComposerSelection,
        text: String,
        branch: String?,
    ): NewTaskStartOutcome {
        fun failure(message: String?) = NewTaskStartOutcome.Refused(
            "Could not start the thread on $machineLabel",
            message?.trim()?.takeIf { it.isNotEmpty() } ?: "$machineLabel did not answer. Try again.",
        ).also { refused -> store.update(requestId) { it.copy(submitting = false, startResult = refused) } }
        val state = store.get(requestId)
        val uploaded = if (state.attachments.isEmpty()) {
            emptyList()
        } else {
            when (val result = coreClient.prepareFleetStartAttachments(fleet.transportEnvironmentId, requestId, state.attachments)) {
                is CoreValueResult.Failure -> return failure(result.message)
                is CoreValueResult.Success -> result.value
            }
        }
        // RN buildFleetThreadStart (use-new-task-fleet.ts:194-197): every attachment must have uploaded, so none is
        // silently dropped; surface an explicit refusal instead of silently returning Ignored.
        if (uploaded.size != state.attachments.size) {
            return failure("Not all attachments could be uploaded. Check your attachments and try again.")
        }
        val localWorktreePath = state.worktreePath.takeIf { state.workspaceMode == NewTaskWorkspaceMode.LOCAL }
        if (state.contextRecords.isNotEmpty()) NewTaskContextRecordsBridge.stage(state.commandId, state.contextRecords)
        val result = coreClient.startFleetThread(
            NewTaskFleetStartRequest(
                transportEnvironmentId = fleet.transportEnvironmentId,
                machineEnvironmentId = project.environmentId,
                projectId = project.id,
                workspaceRoot = project.workspaceRoot,
                workspaceMode = state.workspaceMode,
                branch = fleetStartBranch(state.workspaceMode, localWorktreePath, branch),
                worktreePath = localWorktreePath,
                startFromOrigin = state.startFromOrigin,
                selection = selection,
                text = text,
                uploadedAttachments = uploaded,
                commandId = state.commandId,
                runtimeMode = state.runtimeMode,
                interactionMode = resolveNewTaskInteractionMode(state.interactionMode),
            ),
        )
        return when (result) {
            is NewTaskFleetStartResult.Refused -> {
                // RN: a definite refusal rotates the command id, so editing the draft (removing an oversized file)
                // and sending again is a new start, not an idempotency conflict.
                store.update(requestId) { it.copy(commandId = UUID.randomUUID().toString()) }
                failure(result.message)
            }
            // RN unknown_outcome: the start may have happened, so a retry keeps the id and cannot start it twice.
            is NewTaskFleetStartResult.UnknownOutcome -> failure(result.message)
            is NewTaskFleetStartResult.Started -> {
                // RN rememberExecutionMachine(primaryHost ?? transport, machine): New thread there starts on this machine next.
                coreClient.rememberNewTaskExecutionMachine(fleet.transportEnvironmentId, project.environmentId)
                // RN submittedThreadParams(transport, created): the thread lives on the relaying host's side.
                val started = NewTaskStartOutcome.Started(GoatThreadRef(fleet.transportEnvironmentId, result.threadId))
                store.update(requestId) { it.copy(submitting = false, startResult = started) }
                started
            }
        }
    }
}
