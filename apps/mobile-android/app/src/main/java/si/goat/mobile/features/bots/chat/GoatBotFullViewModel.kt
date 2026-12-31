package si.goat.mobile.features.bots.chat

import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.core.rpc.quoteContext
import si.goat.mobile.features.threads.detail.ComposerContextWireCodec
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import java.time.ZoneId
import java.util.Collections
import java.util.Locale
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import si.goat.mobile.features.bots.GoatBotStreamingTailSource
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.features.bots.LiveGoatBotSendAndProactive
import si.goat.mobile.features.bots.proactive.BotProactiveController
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ComposerDispatchMode
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.find.ConversationFindMatch
import si.goat.mobile.features.settings.FailClosedM4CBiometricAuthorizer
import si.goat.mobile.features.settings.M4CBiometricAuthorizer
import si.goat.mobile.features.settings.M4CBiometricOutcome
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

class GoatBotFullViewModel(
    internal val service: GoatBotFullService = UnconfiguredGoatBotFullService(),
    private val biometricAuthorizer: M4CBiometricAuthorizer = FailClosedM4CBiometricAuthorizer(),
    private val clock: () -> Long = System::currentTimeMillis,
    private val zone: ZoneId = ZoneId.systemDefault(),
    private val locale: Locale = Locale.getDefault(),
    private val queueCalls: GoatBotQueueCalls? = null,
    draftStore: ThreadDraftStore = ThreadDraftStore(persistence = null),
) : ViewModel() {
    private val writeMutex = Mutex()
    private val loadGeneration = AtomicLong(0L)
    private val snapshotEpoch = AtomicLong(0L)
    private val modelSelectGeneration = AtomicLong(0L)
    private var loadJob: Job? = null
    private var updatesJob: Job? = null
    private var streamingTailJob: Job? = null
    private var catchUpJob: Job? = null
    private val projectionDispatcher: CoroutineDispatcher? = (service as? GoatBotStreamingTailSource)?.projectionDispatcher
    private var wasAwayWhileBusy = false
    private var autoRecoveryReloads = 0
    private val discardedEntryIds: MutableSet<String> = Collections.synchronizedSet(HashSet())
    private var cachedEntriesRef: List<GoatBotEntry>? = null
    private var cachedDiscarded: Set<String> = emptySet()
    private var cachedDayEpoch: Long = Long.MIN_VALUE
    private var cachedShowsTaskSteps: Boolean = false
    private var cachedRows: List<GoatBotChatRow> = emptyList()
    private val _uiState = MutableStateFlow(GoatBotFullUiState())
    val uiState: StateFlow<GoatBotFullUiState> = _uiState.asStateFlow()
    private val _transcriptState = MutableStateFlow(GoatBotTranscriptState())
    val transcriptState: StateFlow<GoatBotTranscriptState> = _transcriptState.asStateFlow()
    private val _streamingEntry = MutableStateFlow<GoatBotEntry.Bot?>(null)
    val streamingEntry: StateFlow<GoatBotEntry.Bot?> = _streamingEntry.asStateFlow()

    internal val routineEdits = RoutineEdits(service, viewModelScope, writeMutex, { uiState.value.snapshot }) { applySnapshot(it) }
    private val drafts = GoatBotDrafts(draftStore, viewModelScope, ::edit)
    private val filesController = GoatBotFilesController(service, viewModelScope, { _uiState.value }, ::edit)
    private val homeTasksController = GoatBotHomeTaskController(service, viewModelScope, { _uiState.value }, ::edit)
    private val waitingMessages = GoatBotWaitingMessages(
        service, viewModelScope, writeMutex, queueCalls, discardedEntryIds, { _uiState.value }, ::edit, { applySnapshot(it) }, drafts, ::pullRefresh,
    )
    private val loadRetry = GoatBotLoadRetry(viewModelScope, { _uiState.value }, { writeMutex.isLocked }) { loadInternal(isAutoRecovery = true) }
    private val historyRefreshController = GoatBotHistoryRefreshController(
        service, viewModelScope, loadGeneration, snapshotEpoch, { _uiState.value }, ::edit,
        replaceLoadJob = { job -> loadJob?.cancel(); loadJob = job; loadRetry.follow(job, isAsked = true) },
        ensureLiveUpdates = ::ensureLiveUpdatesStarted,
    )

    init {
        val initial = render(_uiState.value)
        _uiState.value = initial
        _transcriptState.value = initial.toTranscriptState()
        _streamingEntry.value = initial.extractStreamingEntry()
        loadRetry.follow(service.observeLink())
    }

    fun load() = loadInternal(isAutoRecovery = false)

    fun pullRefresh() = historyRefreshController.pullRefresh()

    private fun loadInternal(isAutoRecovery: Boolean) {
        if (!isAutoRecovery) autoRecoveryReloads = 0
        val generation = loadGeneration.incrementAndGet()
        val keepSnapshot = _uiState.value.snapshot != null
        val oldError = _uiState.value.actionErrorMessage.takeIf { isAutoRecovery }
        edit {
            it.copy(
                loadState = if (keepSnapshot || isAutoRecovery) it.loadState else GoatBotLoadState.Loading,
                // A retry nobody asked for takes a message away only once it helped.
                actionErrorMessage = it.actionErrorMessage.takeIf { isAutoRecovery }, olderHistoryFailed = it.olderHistoryFailed && isAutoRecovery,
            )
        }
        loadJob?.cancel()
        // Known as the running load before its first update arrives.
        val job = viewModelScope.launch(start = CoroutineStart.LAZY) {
            if (!keepSnapshot) {
                val saved = service.loadSavedSnapshot()
                if (saved != null && generation == loadGeneration.get()) edit { it.copy(loadState = GoatBotLoadState.Loaded(saved)) }
            }
            when (val result = service.loadSnapshot()) {
                is M4CResult.Failure -> {
                    if (generation != loadGeneration.get()) return@launch
                    edit { state ->
                        if (state.snapshot != null) state.copy(actionErrorMessage = result.error.message)
                        else state.copy(loadState = GoatBotLoadState.Failed(result.error.message))
                    }
                    ensureLiveUpdatesStarted()
                }
                is M4CResult.Success -> {
                    if (generation != loadGeneration.get()) return@launch
                    if (result.value.isOnline && result.value.availability == GoatBotAvailability.READY && !result.value.activeThreadId.isNullOrBlank()) {
                        autoRecoveryReloads = 0
                    }
                    snapshotEpoch.incrementAndGet()
                    // An empty chat says so in its place. Above older messages it is a notice.
                    val notice = result.value.takeIf { it.historyFailed && it.entries.isNotEmpty() }?.let { GoatBotEmptyCopy.historyFailure(it.botName) }
                    edit { s ->
                        val loaded = s.copy(loadState = GoatBotLoadState.Loaded(result.value), olderHistoryFailed = s.olderHistoryFailed && !isAutoRecovery)
                        reconcileBotFilesWithSnapshot(
                            loaded.copy(actionErrorMessage = notice ?: s.actionErrorMessage.takeUnless { it == oldError }), s.snapshot, result.value, explicitReload = true,
                        )
                    }
                    ensureLiveUpdatesStarted()
                }
            }
        }
        loadJob = job
        loadRetry.follow(job, isAsked = !isAutoRecovery)
        ensureLiveUpdatesStarted()
        job.start()
    }

    suspend fun loadAvatarImage(url: String): ByteArray? = service.loadAvatarImage(url)

    private fun ensureLiveUpdatesStarted() {
        if (streamingTailJob?.isActive != true && service is GoatBotStreamingTailSource) {
            streamingTailJob = viewModelScope.launch {
                service.observeStreamingEntry().collect { tail ->
                    val prev = _streamingEntry.value
                    _streamingEntry.value = tail
                    if (prev?.id != tail?.id) {
                        _transcriptState.update { LiveGoatBotFullSupport.withStreamingTail(it, tail) }
                        val active = tail != null
                        if (_uiState.value.hasStreamingTail != active) edit { it.copy(hasStreamingTail = active) }
                    }
                }
            }
        }
        if (updatesJob?.isActive == true) return
        updatesJob = viewModelScope.launch {
            // Each update rebuilds the whole chat off-Main, coalesced so bursts need at most one more pass.
            service.observeUpdates().conflate().collect { showLiveUpdate() }
        }
    }

    private fun isBusy(): Boolean = writeMutex.isLocked || loadJob?.isActive == true

    private suspend fun showLiveUpdate() {
        var attempts = 0
        while (attempts < 8) {
            attempts += 1
            val (observedEpoch, nextSnap, prebuilt) = runProjected {
                var refreshed: M4CResult<GoatBotFullSnapshot>
                var epoch: Long
                do {
                    epoch = snapshotEpoch.get()
                    refreshed = service.refreshFromLocalState()
                } while (epoch != snapshotEpoch.get())
                val snap = (refreshed as? M4CResult.Success)?.value
                val timeline = if (projectionDispatcher != null && snap != null) LiveGoatBotFullSupport.buildTimelineOffMain(snap, snapshotDiscarded(), zone, clock(), locale) else null
                Triple(epoch, snap, timeline)
            }
            if (nextSnap == null) return
            if (observedEpoch != snapshotEpoch.get()) continue
            val current = _uiState.value
            val prevSnap = current.snapshot
            if (isBusy()) {
                val isWriting = writeMutex.isLocked
                if (!nextSnap.isReachable) wasAwayWhileBusy = true
                editWithPrebuilt(prebuilt) { it.withConversationOf(nextSnap, isWriting) }
                val relayChanged = prevSnap != null && prevSnap.attachmentRelayUnavailable != nextSnap.attachmentRelayUnavailable
                if (relayChanged || wasAwayWhileBusy || prevSnap?.chatTabs != nextSnap.chatTabs ||
                    (isWriting && prevSnap?.isReachable == false && nextSnap.isReachable)
                ) catchUpOnceIdle()
                return
            }
            val becameRecoverable = nextSnap.isReachable && (wasAwayWhileBusy || current.loadState is GoatBotLoadState.Failed || prevSnap == null || !prevSnap.isReachable || (prevSnap.activeThreadId.isNullOrBlank() && !nextSnap.activeThreadId.isNullOrBlank()))
            if (becameRecoverable && autoRecoveryReloads < MAX_AUTO_RECOVERY_RELOADS) {
                wasAwayWhileBusy = false; autoRecoveryReloads += 1; loadInternal(isAutoRecovery = true); return
            }
            editWithPrebuilt(prebuilt) { s -> reconcileBotFilesWithSnapshot(s.copy(loadState = GoatBotLoadState.Loaded(nextSnap)), s.snapshot, nextSnap, explicitReload = false) }
            return
        }
    }

    private suspend fun <T> runProjected(block: suspend () -> T): T =
        if (projectionDispatcher != null) withContext(projectionDispatcher) { block() } else block()

    /** A connection that was lost or found during a load or a change is looked at again after it. */
    private fun catchUpOnceIdle() {
        if (catchUpJob?.isActive == true) return
        catchUpJob = viewModelScope.launch {
            while (isBusy()) {
                loadJob?.join()
                writeMutex.withLock { }
            }
            showLiveUpdate()
        }
    }

    fun updateComposer(text: String) {
        val before = _uiState.value
        _uiState.update { it.typed(text) }
        drafts.save(before, _uiState.value)
    }

    /** A dictation may end when another chat is open. Its words belong to the chat it began in. */
    fun updateComposerOf(draftKey: String?, text: String) {
        if (!drafts.saveElsewhere(draftKey, _uiState.value, text)) updateComposer(text)
    }

    /** An edited message stays with the bot it waits for, so it takes no recipient. */
    fun setComposerTarget(target: GoatBotComposerTarget?) = edit { if (it.editingQueuedId != null) it else it.copy(composerTarget = target) }

    /** [context] goes with this message alone and may write it to another bot. */
    fun send(context: GoatBotSendContext? = null) {
        val state = _uiState.value
        if (state.isSending || state.isSwitchingChat || !state.canSubmit || waitingMessages.saveEdit()) return
        val text = state.composerText
        val staged = state.attachments
        val isRouted = context?.isRouted == true
        val quote = state.composerQuote
        val clearing = !isRouted && staged.isEmpty() && GoatBotComposerRules.isClearCommand(text)
        val outgoing = ComposerContextWireCodec.expandCapabilityMentionsForSend(text.trim())
        edit { it.copy(isSending = true, actionErrorMessage = null) }
        val sendContext = if (staged.isEmpty()) quoteContext(quote)
            else quoteContext(quote) + LiveGoatBotSendAndProactive.AttachmentDestination(state.snapshot)
        viewModelScope.launch(sendContext) {
            try {
                writeMutex.withLock {
                    if (!isRouted) GoatBotFollowUpBridge.stage(state.snapshot, state.followUpChoice) else GoatBotFollowUpBridge.clear(state.snapshot)
                    val result = drafts.sending(state.snapshot?.draftKey, text, staged) { when {
                        // Another chat may have opened while this one waited for its turn to send.
                        isAnotherChat(state.snapshot, _uiState.value.snapshot) -> M4CResult.Failure(M4CServiceError.ValidationFailed(LiveGoatBotSendAndProactive.CHAT_CHANGED))
                        clearing -> service.resetSession()
                        context != null -> when (val uploaded = if (staged.isEmpty()) M4CResult.Success(staged) else service.uploadAttachments(staged, context)) {
                            is M4CResult.Failure -> M4CResult.Failure(uploaded.error)
                            is M4CResult.Success -> service.sendMessageWithContext(outgoing, uploaded.value, context)
                        }
                        staged.isNotEmpty() -> when (val uploaded = service.uploadAttachments(staged)) {
                            is M4CResult.Failure -> M4CResult.Failure(uploaded.error)
                            is M4CResult.Success -> service.sendMessageWithAttachments(outgoing, uploaded.value)
                        }
                        else -> service.sendMessage(outgoing)
                    } }
                    when (result) {
                        is M4CResult.Failure -> edit { it.copy(actionErrorMessage = result.error.message) }
                        is M4CResult.Success -> {
                            applySnapshot(result.value, submittedText = text, submittedAttachmentIds = staged.mapTo(HashSet()) { it.id })
                            edit { it.copy(sendGeneration = it.sendGeneration + 1, composerTarget = it.composerTarget.takeIf { now -> now != state.composerTarget }) }
                            drafts.dropQuote(state.snapshot?.draftKey, quote)
                        }
                    }
                }
            } finally { edit { it.copy(isSending = false) } }
        }
    }

    fun respondToApproval(requestId: String, optionId: String) {
        val state = _uiState.value
        if (state.respondingApprovalId != null) return
        if (requestId in state.closedApprovalIds || approvalEntry(state, requestId) == null) {
            edit { it.copy(actionErrorMessage = GoatBotApprovalCopy.unknown(requestId)) }; return
        }
        val request = approvalEntry(state, requestId)!!.request
        val option = request.effectiveOptions.firstOrNull { it.id == optionId }
            ?: run { edit { it.copy(actionErrorMessage = GoatBotApprovalCopy.unknown(requestId)) }; return }
        edit { it.copy(respondingApprovalId = requestId, actionErrorMessage = null) }
        viewModelScope.launch {
            try {
                writeMutex.withLock {
                    if (!passedBiometric(request, option) || !approvalUnchanged(request, option)) return@launch
                    when (val result = service.respondToApproval(requestId, optionId)) {
                        is M4CResult.Failure -> onRespondFailure(requestId, result.error)
                        is M4CResult.Success -> applySnapshot(result.value)
                    }
                }
            } finally { edit { it.copy(respondingApprovalId = null) } }
        }
    }

    fun resolveProposal(proposalId: String, accept: Boolean) {
        if (proposalId in _uiState.value.savingProposalIds) return
        edit { it.copy(savingProposalIds = it.savingProposalIds + proposalId, actionErrorMessage = null) }
        viewModelScope.launch {
            try {
                writeMutex.withLock {
                    when (val result = service.resolveProposal(proposalId, accept)) {
                        is M4CResult.Failure -> edit {
                            it.copy(actionErrorMessage = GoatBotProposalCopy.failure(result.error.message))
                        }
                        is M4CResult.Success -> {
                            val status = if (accept) GoatBotProposalStatus.ACCEPTED else GoatBotProposalStatus.DISMISSED
                            loadGeneration.incrementAndGet()
                            snapshotEpoch.incrementAndGet()
                            edit {
                                it.copy(
                                    loadState = GoatBotLoadState.Loaded(result.value),
                                    settledProposals = it.settledProposals + (proposalId to status),
                                    actionErrorMessage = null,
                                )
                            }
                        }
                    }
                }
            } finally {
                edit { it.copy(savingProposalIds = it.savingProposalIds - proposalId) }
            }
        }
    }

    fun answerQuestion(messageId: String, optionIndex: Int) =
        answer(messageId, { optionIndex in it.options.indices }) { service.answerQuestion(messageId, optionIndex) }

    fun answerQuestionFreeform(messageId: String, text: String) =
        answer(messageId, { text.isNotBlank() }) { service.answerQuestionFreeform(messageId, text.trim()) }

    fun answerQuestionForm(messageId: String, answers: Map<String, List<String>>) =
        answer(messageId, { it.form != null }) { service.answerQuestionForm(messageId, answers) }

    private fun answer(messageId: String, isValid: (GoatBotEntry.Bot) -> Boolean, send: suspend () -> M4CResult<GoatBotFullSnapshot>) {
        val state = _uiState.value
        val question = state.snapshot?.entries?.filterIsInstance<GoatBotEntry.Bot>()?.firstOrNull { it.id == messageId }
        if (messageId in state.answeringMessageIds || question == null || !question.isQuestionOpen || !isValid(question)) return
        edit { it.copy(answeringMessageIds = it.answeringMessageIds + messageId, actionErrorMessage = null) }
        viewModelScope.launch {
            try {
                writeMutex.withLock {
                    when (val result = send()) {
                        is M4CResult.Failure -> edit { it.copy(actionErrorMessage = result.error.message) }
                        is M4CResult.Success -> applySnapshot(result.value)
                    }
                }
            } finally {
                edit { it.copy(answeringMessageIds = it.answeringMessageIds - messageId) }
            }
        }
    }

    fun recordConversationVisit(visitedAtMillis: Long) {
        val snap = _uiState.value.snapshot ?: return
        val envId = snap.environmentId ?: return
        val threadId = snap.activeThreadId ?: return
        val persisted = GoatBotVisitStore.recordVisit(envId, threadId, visitedAtMillis) ?: return
        viewModelScope.launch { service.markVisited(threadId, persisted) }
    }

    fun setRoutineEnabled(routineId: String, enabled: Boolean) {
        val state = _uiState.value
        if (routineId in state.togglingRoutineIds || routineEdits.state.value.busy || state.snapshot?.isOnline != true ||
            state.snapshot?.routineContext?.canOperate == false) return
        val routine = state.snapshot?.routines?.firstOrNull { it.id == routineId } ?: return
        if (routine.workTrigger && state.snapshot?.routineContext?.canManage != true) return
        edit { it.copy(togglingRoutineIds = it.togglingRoutineIds + routineId, actionErrorMessage = null) }
        viewModelScope.launch {
            try {
                writeMutex.withLock {
                    when (val result = service.setRoutineEnabled(routineId, enabled)) {
                        is M4CResult.Failure -> {
                            val message = if (routine.enabled) {
                                GoatBotRoutineFormat.pauseError(result.error.message)
                            } else {
                                GoatBotRoutineFormat.resumeError(result.error.message)
                            }
                            edit { it.copy(actionErrorMessage = message) }
                        }
                        is M4CResult.Success -> applySnapshot(result.value)
                    }
                }
            } finally {
                edit { it.copy(togglingRoutineIds = it.togglingRoutineIds - routineId) }
            }
        }
    }

    fun requestRunRoutine(routineId: String) {
        val state = _uiState.value
        if (routineId in state.runningRoutineIds || routineEdits.state.value.busy || state.snapshot?.isOnline != true ||
            state.snapshot?.routineContext?.canOperate == false) return
        val snapshot = state.snapshot ?: return
        val routine = snapshot.routines.firstOrNull { it.id == routineId } ?: return
        if (routine.schedule is GoatBotRoutineSchedule.Webhook) return
        edit {
            it.copy(
                pendingRunConfirmation = GoatBotRunConfirmation(
                    routineId = routine.id,
                    routineTitle = routine.title,
                    machineName = snapshot.machineName,
                ),
            )
        }
    }

    fun cancelRunRoutine() = edit { it.copy(pendingRunConfirmation = null) }

    fun confirmRunRoutine(confirmation: GoatBotRunConfirmation) {
        val state = _uiState.value
        if (state.pendingRunConfirmation != confirmation) return
        if (confirmation.routineId in state.runningRoutineIds || routineEdits.state.value.busy || state.snapshot?.isOnline != true ||
            state.snapshot?.routineContext?.canOperate == false || state.snapshot?.routines?.none { it.id == confirmation.routineId } != false) return
        edit {
            it.copy(
                pendingRunConfirmation = null,
                runningRoutineIds = it.runningRoutineIds + confirmation.routineId,
                actionErrorMessage = null,
            )
        }
        viewModelScope.launch {
            try {
                writeMutex.withLock {
                    when (val result = service.runRoutineNow(confirmation.routineId)) {
                        is M4CResult.Failure -> edit {
                            it.copy(actionErrorMessage = GoatBotRoutineFormat.runError(result.error.message))
                        }
                        is M4CResult.Success -> applySnapshot(result.value)
                    }
                }
            } finally {
                edit { it.copy(runningRoutineIds = it.runningRoutineIds - confirmation.routineId) }
            }
        }
    }

    fun toggleShowAllRoutines() = edit { it.copy(showAllRoutines = !it.showAllRoutines) }

    fun dismissBanners() = edit { it.copy(actionErrorMessage = null, statusBannerMessage = null) }

    // An error left in the chat stays there; the sheet alerts only for its own actions (RN MobileBotFollowedThread.tsx:48-50).
    fun openHomeSheet() {
        edit {
            it.copy(
                homeSheetOpen = true, findOpen = false, findQuery = "", findMatchEntryIds = emptyList(),
                findMatches = emptyList(), findSelectedIndex = -1, focusedFindMatch = null, actionErrorMessage = null,
            )
        }
        if (uiState.value.snapshot?.routineContext != null) load()
        if (uiState.value.homeTab == GoatBotHomeTab.LIBRARY) filesController.loadBotFiles(force = true)
    }

    fun dismissActionError() = edit { it.copy(actionErrorMessage = null) }

    fun closeHomeSheet() {
        homeTasksController.resetOnSheetClose()
        filesController.resetOnSheetClose()
        edit {
            it.copy(
                homeSheetOpen = false, peekTaskId = null, peekSearchHit = null,
                peekLoading = false, peekFailed = false, peekData = null, taskSearch = GoatBotTaskSearchUiState(),
            )
        }
    }

    fun selectHomeTab(tab: GoatBotHomeTab) {
        edit { it.copy(homeTab = tab) }
        if (tab == GoatBotHomeTab.LIBRARY) filesController.loadBotFiles(force = false)
    }

    fun loadBotFiles(force: Boolean = false) = filesController.loadBotFiles(force)
    fun updateBotFilesSearchQuery(query: String) = filesController.updateSearchQuery(query)
    fun selectBotFilesFilter(filter: GoatBotFilesFilter) = filesController.selectFilter(filter)
    fun showMoreBotFiles() = filesController.showMore()
    fun openBotFilePreview(file: GoatBotLibraryFile) = filesController.openPreview(file)
    fun retryBotFilePreview() = filesController.retryPreview()
    fun closeBotFilePreview() = filesController.closePreview()

    fun toggleShowAllFinishedTasks() = edit { it.copy(showAllFinishedTasks = !it.showAllFinishedTasks) }

    fun toggleWorkTaskExpanded(taskId: String) = edit { state ->
        val next = if (taskId in state.expandedWorkTaskIds) state.expandedWorkTaskIds - taskId else state.expandedWorkTaskIds + taskId
        state.copy(expandedWorkTaskIds = next)
    }

    fun toggleShowSnoozedTasks() = edit { it.copy(showSnoozedTasks = !it.showSnoozedTasks) }

    fun hideSuggestion(suggestionId: GoatBotSuggestionId) = runMutating(
        markBusy = { it.copy(actionErrorMessage = null) }, clearBusy = { it }, call = { service.hideSuggestion(suggestionId) },
    )

    fun stopFollowingThread(environmentId: String, threadId: String) {
        val key = "$environmentId:$threadId"
        if (key in _uiState.value.stoppingFollowedThreadKeys) return
        runMutating(
            markBusy = { it.copy(stoppingFollowedThreadKeys = it.stoppingFollowedThreadKeys + key, actionErrorMessage = null) },
            clearBusy = { it.copy(stoppingFollowedThreadKeys = it.stoppingFollowedThreadKeys - key) },
            call = { service.stopFollowingThread(environmentId, threadId) },
            formatError = { "Could not stop following this thread." },
        )
    }

    fun updateTaskSearchQuery(text: String) = homeTasksController.updateTaskSearchQuery(text)
    fun retryTaskSearch() = homeTasksController.retryTaskSearch()
    fun openTaskPeek(taskId: String, fromSearch: GoatBotTaskSearchHit? = null) = homeTasksController.openTaskPeek(taskId, fromSearch)
    fun closeTaskPeek() = homeTasksController.closeTaskPeek()

    fun openNewChat() {
        val state = _uiState.value
        if (state.isSwitchingChat || state.snapshot?.chatTabsSupported != true) return
        runMutating({ it.copy(isSwitchingChat = true, findOpen = false, findQuery = "", focusedFindMatch = null, actionErrorMessage = null) }, { it.copy(isSwitchingChat = false) }, { service.openNewChat() })
    }

    fun reopenClosedChat() {
        val state = _uiState.value
        val snap = state.snapshot ?: return
        if (state.isSwitchingChat || !snap.chatTabsSupported || !snap.canReopenClosedChat) return
        runMutating({ it.copy(isSwitchingChat = true, findOpen = false, findQuery = "", focusedFindMatch = null, actionErrorMessage = null) }, { it.copy(isSwitchingChat = false) }, { service.reopenClosedChat() })
    }

    fun selectChatTab(tabId: String, threadId: String) {
        val state = _uiState.value
        if (state.isSwitchingChat || state.snapshot?.activeChatTabId == tabId) return
        runMutating({ it.copy(isSwitchingChat = true, findOpen = false, findQuery = "", focusedFindMatch = null, actionErrorMessage = null) }, { it.copy(isSwitchingChat = false) }, { service.selectChatTab(tabId, threadId) })
    }

    /** Shows the chat a thread that was tapped is. */
    fun openChat(threadId: String) {
        val state = _uiState.value
        if (!state.isSwitchingChat && state.snapshot?.activeThreadId == threadId) return
        runMutating({ it.copy(isSwitchingChat = true, findOpen = false, findQuery = "", focusedFindMatch = null, actionErrorMessage = null) }, { it.copy(isSwitchingChat = false) }, { service.openChat(threadId) })
    }

    fun closeChatTab(threadId: String) {
        val state = _uiState.value
        if (state.isSwitchingChat || state.snapshot?.chatTabsSupported != true) return
        runMutating({ it.copy(isSwitchingChat = true, actionErrorMessage = null) }, { it.copy(isSwitchingChat = false) }, { service.closeChatTab(threadId) })
    }

    fun renameChatTab(threadId: String, title: String) {
        if (_uiState.value.isSwitchingChat) return
        runMutating({ it.copy(isSwitchingChat = true, actionErrorMessage = null) }, { it.copy(isSwitchingChat = false) }, { service.renameChatTab(threadId, title) })
    }

    /** Sends a follow-up prompt triggered by a GenUI card inside GOAT Bot chat (`S5-05`). */
    fun sendFollowUp(text: String) {
        val trimmed = text.trim()
        val snap = _uiState.value.snapshot
        if (trimmed.isEmpty() || _uiState.value.isSending || snap?.isOnline != true) return
        runMutating({ it.copy(isSending = true, actionErrorMessage = null) }, { it.copy(isSending = false, sendGeneration = it.sendGeneration + 1) }, {
            GoatBotFollowUpBridge.stage(snap, _uiState.value.followUpChoice)
            service.sendMessage(trimmed)
        })
    }

    fun selectFollowUpMode(mode: ComposerDispatchMode) = edit { it.copy(followUpChoice = mode) }

    fun retryMessage(entryId: String) = waitingMessages.retry(entryId)

    fun editFailedMessage(entryId: String) = waitingMessages.edit(entryId)

    fun cancelQueuedEdit() = waitingMessages.cancelEdit()

    fun discardMessage(entryId: String) = waitingMessages.discard(entryId)

    /** Puts a quote on the message that is being written, or takes it off. A queued message that is being changed keeps its own. */
    fun setQuote(quote: QuotedMessage?) = edit { if (quote != null && it.editingQueuedId != null) it else (if (quote == null) it else it.withoutFind()).copy(composerQuote = quote) }

    fun showStatusFeedback(message: String) { if (message.isNotBlank()) edit { it.copy(statusBannerMessage = message) } }

    fun showActionError(message: String) { if (message.isNotBlank()) edit { it.copy(actionErrorMessage = message) } }

    /** Proactive bot actions (`S3-08`). */
    val proactive = BotProactiveController(service, viewModelScope, clock, zone) { next ->
        edit { s -> s.snapshot?.let { s.copy(loadState = GoatBotLoadState.Loaded(it.copy(proactive = next))) } ?: s }
    }

    fun loadProactiveBriefings(limit: Int = 10) = runProactive { service.loadProactiveBriefings(limit) }

    fun dismissProactiveBriefing(briefingId: String) = runProactive { service.dismissProactiveBriefing(briefingId) }

    private fun runProactive(call: suspend () -> M4CResult<GoatBotProactiveState>) {
        viewModelScope.launch {
            when (val res = call()) {
                is M4CResult.Failure -> edit { it.copy(actionErrorMessage = res.error.message) }
                is M4CResult.Success -> edit { s -> s.snapshot?.let { s.copy(loadState = GoatBotLoadState.Loaded(it.copy(proactive = res.value))) } ?: s }
            }
        }
    }

    fun loadOlderHistory() = historyRefreshController.loadOlderHistory()

    fun openFind() {
        if (_uiState.value.snapshot?.canFindInChat == true) edit { it.copy(findOpen = true, findOpenId = it.findOpenId + 1) }
    }

    fun closeFind() = edit { it.withoutFind() }

    fun updateFindQuery(query: String) = edit { state ->
        val matches = GoatBotFindMatches.findMatches(GoatBotCleanView.filterEntries(state.snapshot), query)
        val idx = matches.lastIndex
        state.copy(findQuery = query, findMatches = matches, findMatchEntryIds = matches.map { it.entryId }, findSelectedIndex = idx, focusedFindMatch = matches.getOrNull(idx))
    }

    fun stepFind(delta: Int) = edit { state ->
        val idx = GoatBotFindMatches.stepIndex(state.findSelectedIndex, state.findMatches.size, delta)
        state.copy(findSelectedIndex = idx, focusedFindMatch = state.findMatches.getOrNull(idx))
    }

    fun revealFindMatch(match: ConversationFindMatch) = edit { state ->
        val idx = state.findMatches.indexOfFirst { it.entryId == match.entryId && it.occurrence == match.occurrence }
        state.copy(findSelectedIndex = if (idx >= 0) idx else state.findSelectedIndex, focusedFindMatch = match)
    }

    /** Populates an empty draft without clobbering non-blank text or attachments (`GoatBotComposerPane.tsx:341-362`). */
    fun tryApplyDraft(draft: String, showOccupiedAlert: Boolean = false): Boolean {
        val state = _uiState.value
        if (state.composerText.isNotBlank() || state.attachments.isNotEmpty()) {
            if (showOccupiedAlert) edit { it.copy(draftOccupiedAlertVisible = true) }
            return false
        }
        // The draft is for this chat's bot, so it takes no recipient picked before.
        edit { it.withoutFind().copy(composerText = draft, composerTarget = null, draftOccupiedAlertVisible = false) }
        return true
    }

    fun dismissDraftOccupiedAlert() = edit { it.copy(draftOccupiedAlertVisible = false) }

    /** Drafts `Set up a routine: ` into the composer (`GoatBotComposerMenu.tsx:47,91`, `MobileBotWork.tsx:407-411`). */
    fun requestNewRoutineDraft() {
        if (tryApplyDraft(GoatBotDraftGuardCopy.NEW_ROUTINE_DRAFT, showOccupiedAlert = true)) {
            edit { it.copy(homeSheetOpen = false) }
        }
    }

    internal fun importAttachments(
        key: String?, count: Int, limitMessage: String, onRead: () -> Unit = {},
        resolve: suspend (Int) -> GoatBotAttachmentResolution,
    ): Boolean = drafts.importFiles(key, count, limitMessage, onRead, resolve, ::addAttachments)

    fun addAttachments(items: List<GoatBotDraftAttachment>, key: String? = null, error: String? = null) {
        if (key != null && drafts.saveFilesElsewhere(key, _uiState.value, items, error)) return
        edit { it.copy(attachments = (it.attachments + items).distinctBy { file -> file.id }, actionErrorMessage = error) }
    }

    fun removeAttachment(id: String) = edit { state ->
        if (state.isSending) state else state.copy(attachments = state.attachments.filterNot { it.id == id })
    }

    fun reportAttachmentError(message: String) { if (message.isNotBlank()) edit { it.copy(actionErrorMessage = message) } }

    fun resetSession() {
        val state = _uiState.value
        val snap = state.snapshot ?: return
        if (state.isResettingSession || !snap.isOnline || !snap.canResetSession) return
        runMutating({ it.copy(isResettingSession = true, actionErrorMessage = null) }, { it.copy(isResettingSession = false) }, { service.resetSession() }, { "${GoatBotResetMemoryCopy.RESET_SESSION_FAILED}: ${it.message}" })
    }

    fun requestResetBotMemory() {
        val snap = _uiState.value.snapshot ?: return
        if (snap.isOnline && snap.canResetBotMemory) edit { it.copy(pendingResetMemoryConfirmation = true) }
    }

    fun cancelResetBotMemory() = edit { it.copy(pendingResetMemoryConfirmation = false) }

    fun confirmResetBotMemory() {
        val state = _uiState.value
        if (!state.pendingResetMemoryConfirmation || state.isResettingMemory) return
        runMutating({ it.copy(pendingResetMemoryConfirmation = false, isResettingMemory = true, actionErrorMessage = null) }, { it.copy(isResettingMemory = false) }, { service.resetBotMemory() }, statusOnSuccess = GoatBotResetMemoryCopy.RESET_SUCCESS)
    }

    fun stopActiveRun() {
        val state = _uiState.value
        if (state.isStoppingRun || state.snapshot?.activeRunId.isNullOrBlank()) return
        runMutating({ it.copy(isStoppingRun = true, stopRequests = it.stopRequests + 1, actionErrorMessage = null) }, { it.copy(isStoppingRun = false) }, { service.stopActiveRun() })
    }

    /** Stops the active turn so a deferred cross-provider model switch applies immediately (`S1-P0-14`). */
    fun switchModelNow() = stopActiveRun()

    fun openModelPicker() {
        val snap = _uiState.value.snapshot ?: return
        if (snap.availableModels.isNotEmpty() && snap.selectedModel != null) edit { it.copy(modelPickerOpen = true) }
    }

    fun closeModelPicker() = edit { it.copy(modelPickerOpen = false) }

    fun selectModel(selection: ComposerSelection) {
        val gen = modelSelectGeneration.incrementAndGet()
        edit { it.copy(modelPickerOpen = false, actionErrorMessage = null) }
        viewModelScope.launch {
            writeMutex.withLock {
                if (gen != modelSelectGeneration.get()) return@launch
                when (val result = service.selectModel(selection)) {
                    is M4CResult.Failure -> if (gen == modelSelectGeneration.get()) edit { it.copy(actionErrorMessage = result.error.message) }
                    is M4CResult.Success -> if (gen == modelSelectGeneration.get()) applySnapshot(result.value)
                }
            }
        }
    }

    private fun runMutating(
        markBusy: (GoatBotFullUiState) -> GoatBotFullUiState,
        clearBusy: (GoatBotFullUiState) -> GoatBotFullUiState,
        call: suspend () -> M4CResult<GoatBotFullSnapshot>,
        formatError: (M4CServiceError) -> String = { it.message },
        statusOnSuccess: String? = null,
    ) {
        edit(markBusy)
        viewModelScope.launch {
            try {
                writeMutex.withLock {
                    when (val result = call()) {
                        is M4CResult.Failure -> edit { it.copy(actionErrorMessage = formatError(result.error)) }
                        is M4CResult.Success -> {
                            applySnapshot(result.value)
                            if (statusOnSuccess != null) edit { it.copy(statusBannerMessage = statusOnSuccess) }
                        }
                    }
                }
            } finally {
                edit(clearBusy)
            }
        }
    }

    private suspend fun passedBiometric(request: GoatBotApprovalRequest, option: GoatBotApprovalOption): Boolean =
        checkGoatBotBiometric(biometricAuthorizer, request, option) { msg -> edit { it.copy(actionErrorMessage = msg) } }

    private suspend fun approvalUnchanged(request: GoatBotApprovalRequest, option: GoatBotApprovalOption): Boolean =
        checkGoatBotApprovalUnchanged(service, request, option) { msg -> edit { it.copy(actionErrorMessage = msg) } }

    private fun onRespondFailure(requestId: String, error: M4CServiceError) =
        edit { applyGoatBotRespondFailure(it, requestId, error) }

    private fun approvalEntry(state: GoatBotFullUiState, requestId: String): GoatBotEntry.Approval? =
        findGoatBotApprovalEntry(state, requestId)

    private fun applySnapshot(
        snapshot: GoatBotFullSnapshot,
        submittedText: String? = null,
        submittedAttachmentIds: Set<String> = emptySet(),
    ) {
        loadGeneration.incrementAndGet()
        snapshotEpoch.incrementAndGet()
        edit { applyGoatBotLoadedSnapshot(it, snapshot, submittedText, submittedAttachmentIds) }
    }

    private fun snapshotDiscarded(): Set<String> = synchronized(discardedEntryIds) { if (discardedEntryIds.isEmpty()) emptySet() else discardedEntryIds.toSet() }
    private fun edit(block: (GoatBotFullUiState) -> GoatBotFullUiState) = editWithPrebuilt(null, block)
    private fun editWithPrebuilt(prebuilt: LiveGoatBotFullSupport.PrebuiltTimeline?, block: (GoatBotFullUiState) -> GoatBotFullUiState) {
        var before = _uiState.value; var nextState: GoatBotFullUiState? = null
        _uiState.update { prev -> render(drafts.follow(prev, block(prev).withoutEditOfAnotherChat()), prebuilt).also { before = prev; nextState = it } }
        nextState?.let {
            drafts.save(before, it)
            val tail = if (service is GoatBotStreamingTailSource) _streamingEntry.value else it.extractStreamingEntry()
            if (service !is GoatBotStreamingTailSource) _streamingEntry.value = tail
            _transcriptState.value = LiveGoatBotFullSupport.withStreamingTail(it.toTranscriptState(), tail)
        }
    }

    private fun render(state: GoatBotFullUiState, prebuilt: LiveGoatBotFullSupport.PrebuiltTimeline? = null): GoatBotFullUiState {
        val now = clock(); val rawEntries = state.snapshot?.entries; val discarded = snapshotDiscarded()
        val filteredState = if (rawEntries != null && discarded.isNotEmpty()) state.copy(loadState = GoatBotLoadState.Loaded(state.snapshot!!.copy(entries = rawEntries.filterNot { it.id in discarded }))) else state
        val entries = filteredState.snapshot?.entries; val showsTaskSteps = filteredState.snapshot?.showsTaskSteps == true; val day = localDayEpoch(now, zone)
        val reuse = when {
            prebuilt != null && rawEntries === prebuilt.sourceEntries && discarded == prebuilt.discarded && day == prebuilt.dayEpoch && showsTaskSteps == prebuilt.showsTaskSteps -> prebuilt.rows
            entries != null && rawEntries === cachedEntriesRef && discarded == cachedDiscarded && day == cachedDayEpoch && showsTaskSteps == cachedShowsTaskSteps -> cachedRows
            else -> null
        }
        val rendered = renderGoatBotUiState(state = filteredState, now = now, zone = zone, locale = locale, reusableRows = reuse)
        cachedEntriesRef = rawEntries; cachedDiscarded = discarded; cachedDayEpoch = day; cachedShowsTaskSteps = showsTaskSteps; cachedRows = rendered.rows
        return rendered
    }

    private companion object {
        const val MAX_AUTO_RECOVERY_RELOADS: Int = 4
    }
}

/** Also when the person goes on in the composer, which Find covers. */
internal fun GoatBotFullUiState.withoutFind() =
    copy(findOpen = false, findQuery = "", findMatchEntryIds = emptyList(), findMatches = emptyList(), findSelectedIndex = -1, focusedFindMatch = null)
