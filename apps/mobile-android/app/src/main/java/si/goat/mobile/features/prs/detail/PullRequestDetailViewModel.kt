package si.goat.mobile.features.prs.detail

import si.goat.mobile.features.prs.data.PullRequestChangedEvent
import si.goat.mobile.features.prs.data.PullRequestLiveSubscriptionStore
import si.goat.mobile.features.prs.data.PullRequestPermissionSignals
import si.goat.mobile.features.prs.data.PullRequestRefreshSignals
import si.goat.mobile.features.prs.data.applyLivePrChangeToDetail
import si.goat.mobile.features.prs.data.findMatchingLivePrChange
import java.util.Locale
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.rpc.hostCallNotAttached
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestActionInput
import si.goat.mobile.features.prs.data.PullRequestForgeActionKind
import si.goat.mobile.features.prs.data.PullRequestMergeMethod
import si.goat.mobile.features.prs.data.PullRequestReactionContent
import si.goat.mobile.features.prs.data.PullRequestReactionInput
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.data.PullRequestUpdateInput
import si.goat.mobile.features.prs.data.PullRequestUpdateMethod
import si.goat.mobile.features.prs.list.PullRequestEnvironmentFallbackResolver
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore

/** The computer accepts the head this phone saw only for these and refuses any other action with one (pr_writes_authorization.rs). */
private val HEAD_BOUND_ACTIONS = setOf(PullRequestAction.MERGE, PullRequestAction.ENABLE_AUTO_MERGE)

/**
 * State holder for the PullRequest detail route (RN `PullRequestRouteScreen.tsx:1-790`,
 * `usePullRequestAction.ts`, `usePullRequestDescription.ts`, `usePullRequestMaintainerEdits.ts`,
 * `usePullRequestLiveChecks.ts`, `usePullRequestStack.ts`, `usePullRequestThreads.ts`,
 * `usePullRequestAgentActions.ts`).
 */
class PullRequestDetailViewModel(
    val target: PullRequestTarget,
    private val coreClient: GoatCoreClient,
    draftStore: ThreadDraftStore,
    private val scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher = Dispatchers.Main.immediate,
    /** False on the single-file screen, whose toolbar needs the pull request and its threads but no activity or stack. */
    private val loadsOverview: Boolean = true,
    private val newTaskDrafts: () -> NewTaskFlowStore? = PullRequestNewTaskDrafts::current,
) {
    private val _state = MutableStateFlow(PullRequestDetailUiState(target = target))
    val state: StateFlow<PullRequestDetailUiState> = _state.asStateFlow()
    private val activeTarget: PullRequestTarget get() = _state.value.target

    private var draftStore: ThreadDraftStore = draftStore
    private val previousPrompts = mutableMapOf<String, String>()
    private var liveChecksJob: Job? = null
    private var liveSubscriptionJob: Job? = null
    private var liveBaselineSeeded = false
    private var lastAppliedLiveChange: PullRequestChangedEvent? = null

    // Each read takes a number; a response applies only while its read is the newest, so a slow older read
    // never replaces a newer one (initial load, pull to refresh and post-write reloads can overlap).
    private val detailReads = AtomicLong(0)
    private val activityReads = AtomicLong(0)
    private val reactionTracker = PullRequestReactionTracker()

    init {
        loadAll(isRefresh = false)
        scope.launch(dispatcher) {
            PullRequestRefreshSignals.changesFor { listOf(target, activeTarget) }.collect {
                fetchAll(isRefresh = true)
                _state.update { it.copy(refreshGeneration = it.refreshGeneration + 1) }
            }
        }
        scope.launch(dispatcher) {
            PullRequestPermissionSignals.changes.collect {
                val environments = (coreClient.loadPullRequestEnvironments() as? CoreValueResult.Success)?.value.orEmpty()
                _state.update { cur -> cur.copy(environment = environments.firstOrNull { it.id == cur.target.environmentId } ?: cur.environment) }
            }
        }
        startLiveSubscriptions()
    }

    fun startLiveSubscriptions() {
        if (liveSubscriptionJob?.isActive == true) return
        if (!liveBaselineSeeded) {
            lastAppliedLiveChange = findMatchingLivePrChange(PullRequestLiveSubscriptionStore.changesByKey.value, _state.value.detail?.url, target)
            liveBaselineSeeded = true
        }
        liveSubscriptionJob = scope.launch(dispatcher) {
            PullRequestLiveSubscriptionStore.changesByKey.collect { byKey ->
                val ev = findMatchingLivePrChange(byKey, _state.value.detail?.url, target) ?: return@collect
                if (ev == lastAppliedLiveChange) return@collect
                lastAppliedLiveChange = ev
                _state.update { cur ->
                    val existing = cur.detail ?: return@update cur
                    cur.copy(detail = applyLivePrChangeToDetail(existing, ev), refreshGeneration = cur.refreshGeneration + 1)
                }
                fetchAll(isRefresh = true)
            }
        }
    }

    fun stopLiveSubscriptions() { liveSubscriptionJob?.cancel(); liveSubscriptionJob = null }

    /** The thread composer drafts agent prompts go into; the shell replaces it when the activity is recreated. */
    fun attachDraftStore(store: ThreadDraftStore) {
        draftStore = store
    }

    /** Set by the screen from navigator.canDraw of a new-thread draft route. */
    fun setCanStartNewThread(canStart: Boolean) {
        if (_state.value.canStartNewThread != canStart) _state.update { it.copy(canStartNewThread = canStart) }
    }

    fun selectTab(tab: PullRequestDetailTab) {
        _state.update { current ->
            if (tab == PullRequestDetailTab.GUIDE && !current.guidesEnabled) current
            else current.copy(selectedTab = tab)
        }
    }

    /** Pull-to-refresh on every tab (PullRequestRouteScreen.tsx:314-328). */
    fun refresh() {
        if (_state.value.isRefreshing) return
        _state.update { it.copy(isRefreshing = true) }
        scope.launch(dispatcher) {
            var completed = false
            try {
                val cur = activeTarget
                coreClient.invalidatePullRequests(cur.environmentId, cur.ref)
                fetchAll(isRefresh = true)
                completed = true
            } finally {
                _state.update {
                    it.copy(
                        isRefreshing = false,
                        refreshGeneration = if (completed) it.refreshGeneration + 1 else it.refreshGeneration,
                    )
                }
            }
        }
    }

    /** Foreground live-checks polling while open and connected (usePullRequestLiveChecks.ts). */
    fun startLiveChecksPolling() {
        if (liveChecksJob?.isActive == true) return
        liveChecksJob = scope.launch(dispatcher) {
            while (isActive) {
                val intervalMs = PullRequestChecksLogic.refreshIntervalMs(_state.value.detail?.checks.orEmpty())
                delay(intervalMs)
                val latest = _state.value
                if (!latest.connected || latest.detail?.state != PullRequestState.OPEN) continue
                when (val result = coreClient.loadPullRequestChecks(latest.target.ref)) {
                    is CoreValueResult.Success -> _state.update { cur ->
                        cur.copy(detail = PullRequestChecksLogic.mergeChecks(cur.detail, result.value))
                    }
                    is CoreValueResult.Failure -> Unit
                }
            }
        }
    }

    fun stopLiveChecksPolling() {
        liveChecksJob?.cancel()
        liveChecksJob = null
    }

    fun buildHeaderActions(canDrawReview: Boolean, canDrawEdit: Boolean): List<PullRequestHeaderActionSpec> =
        _state.value.buildHeaderActions(canDrawReview = canDrawReview, canDrawEdit = canDrawEdit)

    fun selectMergeMethod(method: PullRequestMergeMethod) = _state.update { it.copy(selectedMergeMethod = method) }
    fun requestConfirmClose() = _state.value.detail?.let { pr -> _state.update { it.copy(pendingConfirmation = PullRequestConfirmations.close(pr)) } }
    fun requestConfirmReopen() = _state.value.detail?.let { pr -> _state.update { it.copy(pendingConfirmation = PullRequestConfirmations.reopen(pr)) } }
    fun requestConfirmRevert() = _state.value.detail?.let { pr -> _state.update { it.copy(pendingConfirmation = PullRequestConfirmations.revert(pr)) } }
    fun requestConfirmDeleteBranch() = _state.value.detail?.let { pr -> _state.update { it.copy(pendingConfirmation = PullRequestConfirmations.deleteBranch(pr)) } }
    fun requestConfirmApproveWorkflows() = _state.value.detail?.let { pr -> _state.update { it.copy(pendingConfirmation = PullRequestConfirmations.approveWorkflows(pr)) } }
    fun requestConfirmMerge(action: PullRequestAction, method: PullRequestMergeMethod?) =
        PullRequestConfirmations.merge(_state.value, action, method)?.let { c -> _state.update { it.copy(pendingConfirmation = c) } }
    fun dismissConfirmation() = _state.update { it.copy(pendingConfirmation = null, pendingForgeAction = null) }
    fun dismissAlert() = _state.update { it.copy(alert = null) }

    fun confirmPendingAction() {
        val pending = _state.value.pendingConfirmation ?: return
        _state.update { it.copy(pendingConfirmation = null) }
        when (pending.action) {
            PullRequestAction.MERGE,
            PullRequestAction.ENABLE_AUTO_MERGE,
            PullRequestAction.DISABLE_AUTO_MERGE,
            -> performMergeAction(pending.action, pending.mergeMethod)
            else -> performAction(pending.action)
        }
    }

    fun performAction(action: PullRequestAction, updateMethod: PullRequestUpdateMethod? = null) {
        val current = _state.value
        val pr = current.detail ?: return
        if (!current.isActionAvailable(action)) return
        _state.update { it.copy(actionBusy = true) }
        scope.launch(dispatcher) {
            try {
                val curTarget = activeTarget
                val result = coreClient.runPullRequestAction(
                    PullRequestActionInput(
                        curTarget.ref, action, headSha = pr.headSha.takeIf { action in HEAD_BOUND_ACTIONS }, updateMethod = updateMethod,
                    ),
                )
                _state.update { it.copy(actionBusy = false) }
                when (result) {
                    is CoreValueResult.Failure -> {
                        val isMr = ChangeRequestTerminology.forProvider(pr.provider).singular == "merge request"
                        val title = if (isMr) "Couldn't update this merge request" else "Couldn't update this pull request"
                        _state.update { it.copy(alert = PullRequestAlert(title, result.message.ifBlank { "Try again." })) }
                    }
                    is CoreValueResult.Success -> {
                        coreClient.invalidatePullRequests(curTarget.environmentId, curTarget.ref)
                        PullRequestRefreshSignals.changed(curTarget)
                    }
                }
            } finally {
                _state.update { it.copy(actionBusy = false) }
            }
        }
    }

    /** Asks before [kind] runs on the head on screen; nothing happens when it does not apply any more. */
    fun requestForgeAction(kind: PullRequestForgeActionKind, locale: Locale = Locale.getDefault()) = _state.update { cur ->
        val pr = cur.detail
        if (pr == null || cur.actionBusy || kind !in cur.forgeActions) cur
        else cur.copy(pendingForgeAction = PullRequestForgeActionStrings.confirmation(pr, kind, locale))
    }

    fun confirmForgeAction(locale: Locale = Locale.getDefault()) {
        val pending = _state.value.pendingForgeAction ?: return
        if (_state.value.actionBusy) return
        _state.update { it.copy(pendingForgeAction = null, actionBusy = true) }
        scope.launch(dispatcher) {
            try {
                val curTarget = activeTarget
                // A route opened from a link may not carry the host the pull request is on.
                val ref = curTarget.ref.let { it.copy(host = it.host ?: changeRequestHost(_state.value.detail?.url)) }
                val result = pullRequestForgeCallsFor(coreClient)?.runAction(ref, pending.action) ?: hostCallNotAttached()
                if (result is CoreValueResult.Failure) {
                    val message = result.message.ifBlank { PullRequestForgeActionStrings.tryAgain(locale) }
                    _state.update { it.copy(alert = PullRequestAlert(PullRequestForgeActionStrings.actionFailed(locale), message)) }
                }
                // Also after a failure: the queue or the head may have moved, which is what the computer refused.
                coreClient.invalidatePullRequests(curTarget.environmentId, curTarget.ref)
                PullRequestRefreshSignals.changed(curTarget)
            } finally {
                _state.update { it.copy(actionBusy = false) }
            }
        }
    }

    private fun performMergeAction(action: PullRequestAction, method: PullRequestMergeMethod?) {
        val current = _state.value
        val pr = current.detail ?: return
        if (current.mergeBusy) return
        _state.update { it.copy(mergeBusy = true) }
        scope.launch(dispatcher) {
            try {
                val curTarget = activeTarget
                val result = coreClient.runPullRequestAction(
                    PullRequestActionInput(
                        ref = curTarget.ref,
                        action = action,
                        headSha = pr.headSha.takeIf { action in HEAD_BOUND_ACTIONS },
                        mergeMethod = if (action == PullRequestAction.DISABLE_AUTO_MERGE) null else method,
                    ),
                )
                _state.update { it.copy(mergeBusy = false) }
                coreClient.invalidatePullRequests(curTarget.environmentId, curTarget.ref)
                PullRequestRefreshSignals.changed(curTarget)
                if (result is CoreValueResult.Failure) {
                    _state.update {
                        it.copy(
                            alert = PullRequestAlert("Couldn't complete the merge action", result.message.ifBlank { "Try again." }),
                        )
                    }
                }
            } finally {
                _state.update { it.copy(mergeBusy = false) }
            }
        }
    }

    /** usePullRequestMaintainerEdits.ts:28-51. */
    fun toggleMaintainerEdits() {
        val current = _state.value
        val pr = current.detail ?: return
        if (current.maintainerEditsSaving || !current.permissions.canEditMaintainerEdits) return
        val next = !current.maintainerEditsValue
        val previousChoice = current.maintainerEditsChoice
        _state.update {
            it.copy(
                maintainerEditsSaving = true,
                maintainerEditsChoice = MaintainerEditsChoice(pr.url, it.detailReadVersion, next),
            )
        }
        scope.launch(dispatcher) {
            var settled = false
            try {
                val curTarget = activeTarget
                val result = coreClient.updatePullRequest(
                    PullRequestUpdateInput(ref = curTarget.ref, maintainerCanModify = next),
                )
                settled = true
                when (result) {
                    is CoreValueResult.Failure -> _state.update {
                        it.copy(
                            maintainerEditsSaving = false,
                            maintainerEditsChoice = previousChoice,
                            alert = PullRequestAlert("Could not save maintainer access", result.message.ifBlank { "Try again." }),
                        )
                    }
                    is CoreValueResult.Success -> {
                        _state.update { it.copy(maintainerEditsSaving = false) }
                        coreClient.invalidatePullRequests(curTarget.environmentId, curTarget.ref)
                        fetchAll(isRefresh = true)
                    }
                }
            } finally {
                _state.update {
                    if (!settled) it.copy(maintainerEditsSaving = false, maintainerEditsChoice = previousChoice)
                    else it.copy(maintainerEditsSaving = false)
                }
            }
        }
    }

    /** usePullRequestDescription.ts:31-62. */
    fun toggleDescriptionTask(markerOffset: Int, checked: Boolean): Boolean {
        val current = _state.value
        val pr = current.detail ?: return false
        if (!current.permissions.canEditChangeRequest) return false
        val body = current.effectiveDescriptionBody
        val nextBody = PullRequestMarkdownLogic.setTaskChecked(body, markerOffset, checked)
        if (nextBody == body) return false
        _state.update {
            it.copy(
                descriptionDraft = PullRequestEditingLogic.startDescriptionSave(it.descriptionDraft, pr.url, it.detailReadVersion, nextBody),
            )
        }
        scope.launch(dispatcher) {
            var settled = false
            try {
                val curTarget = activeTarget
                val result = coreClient.updatePullRequest(PullRequestUpdateInput(ref = curTarget.ref, body = nextBody))
                val saved = result is CoreValueResult.Success
                settled = true
                _state.update {
                    val nextDraft = PullRequestEditingLogic.settleDescriptionSave(it.descriptionDraft, pr.url, saved)
                    it.copy(
                        descriptionDraft = nextDraft,
                        alert = if (result is CoreValueResult.Failure) {
                            PullRequestAlert("Could not save the description", result.message.ifBlank { "Try again." })
                        } else {
                            it.alert
                        },
                    )
                }
                if (saved) coreClient.invalidatePullRequests(curTarget.environmentId, curTarget.ref)
                if ((_state.value.descriptionDraft?.saves ?: 0) == 0) fetchAll(isRefresh = true)
            } finally {
                if (!settled) {
                    _state.update {
                        it.copy(descriptionDraft = PullRequestEditingLogic.settleDescriptionSave(it.descriptionDraft, pr.url, saved = false))
                    }
                }
            }
        }
        return true
    }

    /** PullRequestReactions.tsx:47-70 with per-content sequence fence & host cache invalidation (S1-P1-18). */
    fun toggleReaction(content: PullRequestReactionContent, reacted: Boolean) {
        val current = _state.value
        if (!current.permissions.canReact) return
        val sig = PullRequestReactionsLogic.signature(current.activity?.reactions.orEmpty())
        val seq = reactionTracker.begin(content)
        _state.update {
            it.copy(
                pendingReactionsSignature = sig,
                pendingReactions = it.pendingReactions + (content to reacted),
            )
        }
        scope.launch(dispatcher) {
            var trackerFinished = false
            try {
                val curTarget = activeTarget
                val result = coreClient.setPullRequestReaction(
                    PullRequestReactionInput(ref = curTarget.ref, content = content, reacted = reacted, subjectId = null),
                )
                when (result) {
                    is CoreValueResult.Failure -> {
                        val owned = reactionTracker.finish(content, seq)
                        trackerFinished = true
                        if (owned) {
                            _state.update {
                                it.copy(
                                    pendingReactions = it.pendingReactions - content,
                                    alert = PullRequestAlert("Couldn't save the reaction", "Try again in a moment."),
                                )
                            }
                        }
                    }
                    is CoreValueResult.Success -> {
                        if (reactionTracker.isLatest(content, seq)) {
                            coreClient.invalidatePullRequests(curTarget.environmentId, curTarget.ref)
                            reactionTracker.finish(content, seq)
                            trackerFinished = true
                            reloadActivityOnly()
                        } else {
                            reactionTracker.finish(content, seq)
                            trackerFinished = true
                        }
                    }
                }
            } finally {
                if (!trackerFinished && reactionTracker.finish(content, seq)) {
                    _state.update { it.copy(pendingReactions = it.pendingReactions - content) }
                }
            }
        }
    }

    fun retryStackLookup() {
        val pr = _state.value.detail ?: return
        val env = _state.value.environment ?: return
        if (!env.linksThreads || !pr.capabilities.stacks) return
        scope.launch(dispatcher) { loadStack() }
    }

    /**
     * Executes an agent task (SLICE-detail.md + RN `usePullRequestAgentActions.ts` + `usePullRequestThreads.ts`).
     * [filePath] is the diff file on screen, when there is one.
     */
    fun runAgentTask(task: PullRequestAgentTask, threadId: String? = null, filePath: String? = null): GoatThreadTarget? {
        val s = _state.value
        val pr = s.detail ?: return null
        val actionSpec = PullRequestAgentLogic.actions(pr, s.canWatch).firstOrNull { it.task == task } ?: return null
        val thread = PullRequestAgentLogic.defaultThread(s.linkedThreads, threadId)
        if (threadId != null && threadId != "new" && thread == null) return null
        val curTarget = s.target
        if (task == PullRequestAgentTask.ASK && thread != null && (!s.canAsk || thread.archivedAt != null)) {
            return GoatThreadTarget.Existing(GoatThreadRef(curTarget.environmentId, thread.id))
        }
        if (!s.canAsk || actionSpec.disabled) return null

        val terminology = s.terminology
        val targetThread = thread?.takeIf { it.archivedAt == null }
        if (targetThread != null) {
            // The thread screen reads its draft under the client's key, which names the machine as well as the thread.
            val draftKey = coreClient.threadKey(curTarget.environmentId, targetThread.id)
            val previous = previousPrompts[draftKey]
            draftStore.mutate(draftKey) { entry ->
                entry.copy(
                    draftText = PullRequestHelperPrompts.replaceIn(entry.draftText, pr, task, terminology, previous, filePath),
                    draftRevision = entry.draftRevision + 1L,
                )
            }
            previousPrompts[draftKey] = PullRequestAgentLogic.prompt(task, terminology)
            return GoatThreadTarget.Existing(GoatThreadRef(curTarget.environmentId, targetThread.id))
        }

        if (!s.canStartNewThread) return null

        if (s.connected && s.environment?.canWriteSourceControl != true) {
            _state.update {
                it.copy(
                    alert = PullRequestAlert(
                        "Couldn't open a thread",
                        "Starting work from this ${terminology.shortLabel} requires source control write access.",
                    ),
                )
            }
            return null
        }

        val promptText = PullRequestAgentLogic.prompt(task, terminology)
        val extras = buildMap {
            put("title", "Ask about #${pr.number}")
            if (promptText.isNotEmpty()) put("prompt", promptText)
        }
        val draft = GoatThreadDraft(environmentId = curTarget.environmentId, projectId = curTarget.projectId, extras = extras)
        // RN writes the draft before it opens it (usePullRequestThreads.ts:97-147): a worktree on the head, then the prompt.
        val project = NewTaskProjectRef(curTarget.environmentId, curTarget.projectId)
        newTaskDrafts()?.let { PullRequestHelperPrompts.writeNewTask(it, draft.requestId, project, pr, task, terminology, filePath) }
        return GoatThreadTarget.Draft(draft)
    }

    /** Dispatches an anchored menu event id (`"<task>"` or `"<task>:<threadId|new>"`). */
    fun selectAgentEvent(eventId: String, filePath: String? = null): GoatThreadTarget? {
        val task = PullRequestAgentTask.entries.firstOrNull {
            eventId == it.wire || eventId.startsWith("${it.wire}:")
        } ?: return null
        val suffix = if (eventId == task.wire) null else eventId.removePrefix("${task.wire}:")
        return runAgentTask(task, suffix, filePath)
    }

    private fun loadAll(isRefresh: Boolean) {
        scope.launch(dispatcher) { fetchAll(isRefresh) }
    }

    private fun applyResolvedTarget(effectiveTarget: PullRequestTarget, env: si.goat.mobile.features.prs.data.PullRequestEnvironment?) {
        _state.update { cur ->
            val nextTab = if (env?.reviewGuidesEnabled != true && cur.selectedTab == PullRequestDetailTab.GUIDE) PullRequestDetailTab.OVERVIEW else cur.selectedTab
            cur.copy(target = effectiveTarget, environment = env, selectedTab = nextTab)
        }
    }

    private suspend fun fetchAll(isRefresh: Boolean) {
        val read = detailReads.incrementAndGet()
        if (!isRefresh) _state.update { it.copy(isLoading = true, errorMessage = null, isUnavailable = false) }
        try {
            val allEnvs = (coreClient.loadPullRequestEnvironments() as? CoreValueResult.Success)?.value.orEmpty()
            var effectiveTarget = PullRequestEnvironmentFallbackResolver.resolveFallbackTarget(
                activeTarget, coreClient.newTaskCatalog.value, allEnvs,
            ) ?: activeTarget
            var env = allEnvs.firstOrNull { it.id == effectiveTarget.environmentId }
            if (read != detailReads.get()) return
            applyResolvedTarget(effectiveTarget, env)

            var detailResult = coreClient.loadPullRequestDetail(effectiveTarget.ref)
            if (read != detailReads.get()) return
            if (detailResult is CoreValueResult.Failure) {
                val fallback = PullRequestEnvironmentFallbackResolver.resolveFallbackTarget(
                    effectiveTarget, coreClient.newTaskCatalog.value, allEnvs, treatRequestedAsFailed = true,
                )
                if (fallback != null && fallback != effectiveTarget) {
                    val fallbackDetail = coreClient.loadPullRequestDetail(fallback.ref)
                    if (read != detailReads.get()) return
                    if (fallbackDetail is CoreValueResult.Success) {
                        effectiveTarget = fallback
                        env = allEnvs.firstOrNull { it.id == effectiveTarget.environmentId }
                        applyResolvedTarget(effectiveTarget, env)
                        detailResult = fallbackDetail
                    }
                }
            }
            when (val resolvedResult = detailResult) {
                is CoreValueResult.Failure -> {
                    _state.update { it.copy(isLoading = false, errorMessage = resolvedResult.message, isUnavailable = resolvedResult.isUnavailable) }
                    return
                }
                is CoreValueResult.Success -> {
                    val detail = resolvedResult.value
                    _state.update { cur ->
                        val nextVersion = cur.detailReadVersion + 1
                        cur.copy(
                            target = effectiveTarget,
                            detail = detail,
                            detailReadVersion = nextVersion,
                            isLoading = false,
                            errorMessage = null,
                            isUnavailable = false,
                            maintainerEditsChoice = PullRequestEditingLogic.maintainerEditsInForce(
                                cur.maintainerEditsChoice, detail.url, nextVersion, cur.maintainerEditsSaving,
                            ),
                            descriptionDraft = PullRequestEditingLogic.descriptionDraftInForce(
                                cur.descriptionDraft, detail.url, nextVersion,
                            ),
                        )
                    }
                    if (loadsOverview) reloadActivityOnly()
                    if (env?.linksThreads == true) {
                        loadLinkedThreads()
                        if (loadsOverview && detail.capabilities.stacks) loadStack()
                    }
                }
            }
        } finally {
            if (read == detailReads.get() && _state.value.isLoading) _state.update { it.copy(isLoading = false) }
        }
    }

    private suspend fun reloadActivityOnly() {
        val read = activityReads.incrementAndGet()
        val act = coreClient.loadPullRequestActivity(activeTarget.ref)
        if (read != activityReads.get()) return
        when (act) {
            is CoreValueResult.Success -> _state.update { cur ->
                val sig = PullRequestReactionsLogic.signature(act.value.reactions)
                cur.copy(
                    activity = act.value,
                    pendingReactionsSignature = sig,
                    pendingReactions = reactionTracker.retainInFlight(cur.pendingReactions),
                )
            }
            is CoreValueResult.Failure -> Unit
        }
    }

    private suspend fun loadLinkedThreads() {
        _state.update { it.copy(linkedThreadsLoading = true) }
        try {
            when (val result = coreClient.loadPullRequestLinkedThreads(activeTarget.ref)) {
                is CoreValueResult.Success -> _state.update {
                    it.copy(linkedThreads = result.value, linkedThreadsLoading = false)
                }
                is CoreValueResult.Failure -> _state.update { it.copy(linkedThreadsLoading = false) }
            }
        } finally {
            _state.update { it.copy(linkedThreadsLoading = false) }
        }
    }

    private suspend fun loadStack() {
        when (val result = coreClient.loadPullRequestStack(activeTarget.ref)) {
            is CoreValueResult.Success -> _state.update {
                it.copy(stack = result.value, stackFresh = true, stackError = null)
            }
            is CoreValueResult.Failure -> _state.update {
                it.copy(stackFresh = false, stackError = result.message)
            }
        }
    }
}
