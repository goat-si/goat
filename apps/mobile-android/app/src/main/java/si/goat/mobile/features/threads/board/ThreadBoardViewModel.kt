package si.goat.mobile.features.threads.board

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

class ThreadBoardViewModel(
    private val client: ThreadBoardClient,
    boardId: String,
    canWrite: Boolean = true,
    private val newRequestId: () -> String = { java.util.UUID.randomUUID().toString() },
    threadId: String? = null,
    initialLoadState: ThreadBoardLoadState = ThreadBoardLoadState.Ready,
    private val rescueClient: BoardRescueClient? = null,
) : ViewModel() {
    private val _uiState = MutableStateFlow(
        ThreadBoardUiState(
            boardId = boardId,
            canWrite = canWrite,
            threadId = threadId,
            loadState = initialLoadState,
            hasRescueClient = rescueClient != null,
        ),
    )
    val uiState: StateFlow<ThreadBoardUiState> = _uiState.asStateFlow()

    /** RN MobileBoardHost.tsx:99-102: loading state keeps an open sheet showing a spinner. */
    fun applyLoading() {
        _uiState.update { it.copy(loadState = ThreadBoardLoadState.Loading) }
    }

    /** RN MobileBoardHost.tsx:48-52,103-113: records board load/remote failure with error code. */
    fun applyError(
        message: String = "",
        code: String? = null,
        boardKnown: Boolean = false,
    ) {
        _uiState.update {
            it.copy(loadState = ThreadBoardLoadState.Error(message = message, code = code, boardKnown = boardKnown))
        }
    }

    /** RN MobileBoardHost.tsx:108 & useMobileBoard.ts:283: Try again transitions to loading and reloads the board. */
    fun retryLoad() {
        _uiState.update { it.copy(loadState = ThreadBoardLoadState.Loading) }
        client.reload(_uiState.value.boardId)
    }

    fun applySnapshot(
        events: List<BoardEvent>,
        receipts: Map<String, BoardReceiptState>,
        memberships: List<BoardMembership>,
        activeCount: Int,
        channels: List<BoardChannel> = emptyList(),
        threadTitles: Map<String, String> = emptyMap(),
        plan: BoardPlanView = BoardPlanView(),
        activeRunIds: Map<String, String>? = null,
        forceStopAllowed: Boolean? = null,
        threadForceStopSupported: Boolean? = null,
    ) {
        _uiState.update { current ->
            val updated = current.copy(
                loadState = ThreadBoardLoadState.Ready,
                events = events,
                receipts = receipts,
                memberships = memberships,
                activeCount = activeCount,
                channelRecords = channels,
                threadTitles = threadTitles,
                plan = plan,
                activeRunIds = activeRunIds ?: current.activeRunIds,
                forceStopAllowed = forceStopAllowed ?: current.forceStopAllowed,
                threadForceStopSupported = threadForceStopSupported ?: current.threadForceStopSupported,
            )
            updated.copy(rescue = pruneStaleForceStopConfirmation(updated.rescue, updated.rescueRows))
        }
    }

    /** Updates live thread run ids and force-stop permissions/capabilities (RN MobileBoardRescue.tsx:26-30,41-47). */
    fun applyRescueContext(
        activeRunIds: Map<String, String> = _uiState.value.activeRunIds,
        forceStopAllowed: Boolean = _uiState.value.forceStopAllowed,
        threadForceStopSupported: Boolean = _uiState.value.threadForceStopSupported,
        threadTitles: Map<String, String> = _uiState.value.threadTitles,
    ) {
        _uiState.update { current ->
            val updated = current.copy(
                activeRunIds = activeRunIds,
                forceStopAllowed = forceStopAllowed,
                threadForceStopSupported = threadForceStopSupported,
                threadTitles = threadTitles,
            )
            updated.copy(rescue = pruneStaleForceStopConfirmation(updated.rescue, updated.rescueRows))
        }
    }

    fun applyReceipt(eventId: String, state: BoardReceiptState) {
        _uiState.update { current ->
            val advanced = advanceBoardReceipt(current.receipts[eventId], state)
            if (current.receipts[eventId] == advanced) {
                current
            } else {
                current.copy(receipts = current.receipts + (eventId to advanced))
            }
        }
    }

    /** RN MobileBoardHost.tsx:77-80: switching channels clears any active jump/highlight. */
    fun selectChannel(channel: String) {
        _uiState.update { it.copy(channel = channel, jumpedEventSeq = null, highlightedEventSeq = null) }
    }

    /** RN MobileBoardHost.tsx:81-85 & MobileBoardTimeline.tsx:28-47: switch channel if needed, arm scroll & highlight. */
    fun jumpToEvent(
        seq: Long,
        reduceMotion: Boolean = false,
        wide: Boolean = false,
    ): BoardEventJumpResolution {
        lateinit var resolved: BoardEventJumpResolution
        _uiState.update { current ->
            resolved = resolveBoardEventJump(
                events = current.events,
                selectedChannel = current.channel,
                seq = seq,
                wide = wide,
                hasChannels = current.channels.isNotEmpty(),
            )
            current.copy(
                channel = resolved.channel,
                jumpedEventSeq = seq,
                jumpNonce = current.jumpNonce + 1,
                highlightedEventSeq = if (!reduceMotion && !resolved.isMissing) seq else null,
            )
        }
        return resolved
    }

    /** RN MobileBoardTimeline.tsx:43-47: clear the 200ms highlight unless a newer jump replaced it. */
    fun clearEventHighlight(expectedNonce: Int? = null) {
        _uiState.update { current ->
            if (expectedNonce != null && current.jumpNonce != expectedNonce) current
            else if (current.highlightedEventSeq == null) current
            else current.copy(highlightedEventSeq = null)
        }
    }

    /** RN MobileBoardHost.tsx:86-89: clear active jump and highlight on sheet close. */
    fun clearEventJump() {
        _uiState.update { current ->
            if (!current.hasActiveEventJump) current
            else current.copy(jumpedEventSeq = null, highlightedEventSeq = null)
        }
    }

    /** RN MobileBoardHost.tsx:94-97 (U7-06): Back clears an active jump/highlight before closing the sheet. */
    fun handleBack(): Boolean {
        var consumed = false
        _uiState.update { current ->
            if (!current.hasActiveEventJump) {
                current
            } else {
                consumed = true
                current.copy(jumpedEventSeq = null, highlightedEventSeq = null)
            }
        }
        return consumed
    }

    /** Edits the draft of the member it is shown for; nothing to edit while no member is active. */
    fun updateDraft(text: String) {
        _uiState.update { state ->
            val memberId = steerRecipientId(state.recipient) ?: return@update state
            state.copy(steer = editSteerDraft(state.steer, memberId, text))
        }
    }

    fun selectMember(memberId: String) {
        _uiState.update { state ->
            if (memberId !in state.activeMemberIds) return@update state
            state.copy(steer = pickSteerTarget(state.steer, memberId, state.activeMemberIds))
        }
    }

    fun toggleHold() {
        _uiState.update { state ->
            if (!state.canToggleHold) return@update state
            state.copy(steer = state.steer.copy(held = !state.steer.held))
        }
    }

    fun resolve(rootEventId: String) {
        val snapshot = _uiState.value
        if (!snapshot.writable) {
            _uiState.update { it.copy(errorMessage = boardResolveErrorMessage("unavailable")) }
            return
        }
        val item = snapshot.attention.firstOrNull { it.rootEventId == rootEventId } ?: return
        if (rootEventId in snapshot.resolvingRoots) return
        _uiState.update { it.copy(resolvingRoots = it.resolvingRoots + rootEventId, errorMessage = null) }
        viewModelScope.launch {
            try {
                for (entry in item.entries) {
                    when (val result = client.ack(snapshot.boardId, entry.eventId, BoardReceiptState.RESOLVED)) {
                        is BoardWriteResult.Ok -> applyReceipt(entry.eventId, BoardReceiptState.RESOLVED)
                        is BoardWriteResult.Refused -> {
                            _uiState.update { it.copy(errorMessage = boardResolveErrorMessage(result.code)) }
                            return@launch
                        }
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                _uiState.update { it.copy(errorMessage = boardResolveErrorMessage("unavailable")) }
            } finally {
                _uiState.update { it.copy(resolvingRoots = it.resolvingRoots - rootEventId) }
            }
        }
    }

    fun clearAllStale() {
        val snapshot = _uiState.value
        if (!snapshot.writable) {
            _uiState.update { it.copy(errorMessage = boardResolveErrorMessage("unavailable")) }
            return
        }
        val staleItems = snapshot.staleAttention
        val eventIds = staleItems.flatMap { item ->
            item.entries
                .filter { isBoardAttentionEntryStale(it, snapshot.events, snapshot.memberships) }
                .map { it.eventId }
        }
        if (eventIds.isEmpty()) return
        val roots = staleItems.map { it.rootEventId }.toSet()
        _uiState.update { it.copy(resolvingRoots = it.resolvingRoots + roots, errorMessage = null) }
        viewModelScope.launch {
            try {
                for (eventId in eventIds) {
                    when (val result = client.ack(snapshot.boardId, eventId, BoardReceiptState.RESOLVED)) {
                        is BoardWriteResult.Ok -> applyReceipt(eventId, BoardReceiptState.RESOLVED)
                        is BoardWriteResult.Refused -> {
                            _uiState.update { it.copy(errorMessage = boardResolveErrorMessage(result.code)) }
                            return@launch
                        }
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                _uiState.update { it.copy(errorMessage = boardResolveErrorMessage("unavailable")) }
            } finally {
                _uiState.update { it.copy(resolvingRoots = it.resolvingRoots - roots) }
            }
        }
    }

    /** Quick steer send (MobileBoardSteer.tsx:66-92): an instruction to the selected member only. */
    fun post() {
        val snapshot = _uiState.value
        if (!snapshot.writable || snapshot.steer.held) return
        val memberId = snapshot.selectedMemberId ?: return
        val attempt = nextSteerAttempt(snapshot.steer, memberId, snapshot.draft, newRequestId) ?: return
        _uiState.update { it.copy(steer = it.steer.copy(pending = attempt)) }
        viewModelScope.launch {
            val ok = try {
                client.post(
                    snapshot.boardId,
                    BoardPostInput(kind = BoardPostKind.INSTRUCTION, text = attempt.text, to = listOf(attempt.memberId)),
                    attempt.clientRequestId,
                ) is BoardWriteResult.Ok
            } catch (cancelled: CancellationException) {
                _uiState.update { it.copy(steer = finishSteerSend(it.steer, attempt, ok = false)) }
                throw cancelled
            } catch (_: Exception) {
                false
            }
            _uiState.update { it.copy(steer = finishSteerSend(it.steer, attempt, ok)) }
        }
    }

    /** RN's Try again sends again; the same text to the same member keeps its request id. */
    fun retry() = post()

    fun expandOutcomes() {
        _uiState.update { it.copy(outcomesExpanded = true) }
    }

    fun updateOutcomeDraft(text: String) {
        _uiState.update { it.copy(outcomeDraft = text) }
    }

    /**
     * Add outcome (MobileBoardOverview.tsx:35-52): the whole plan at the revision the person saw plus the new outcome.
     * A stale revision is a conflict the person resolves by reloading; any other refusal or a thrown call is a failure.
     */
    fun addOutcome() {
        val snapshot = _uiState.value
        if (!snapshot.canAddOutcome) return
        val input = boardPlanWithOutcome(snapshot.plan, newRequestId(), snapshot.outcomeDraft)
        _uiState.update { it.copy(planSaving = true) }
        viewModelScope.launch {
            val result = try {
                client.updatePlan(snapshot.boardId, input)
            } catch (cancelled: CancellationException) {
                _uiState.update { it.copy(planSaving = false) }
                throw cancelled
            } catch (_: Exception) {
                BoardWriteResult.Refused("unavailable", "")
            }
            _uiState.update { current ->
                when (result) {
                    is BoardWriteResult.Ok -> current.copy(
                        planSaving = false,
                        planConflict = false,
                        planFailed = false,
                        outcomeDraft = if (current.outcomeDraft == snapshot.outcomeDraft) "" else current.outcomeDraft,
                    )
                    is BoardWriteResult.Refused -> current.copy(
                        planSaving = false,
                        planConflict = result.code == BOARD_PLAN_CONFLICT_CODE,
                        planFailed = result.code != BOARD_PLAN_CONFLICT_CODE,
                    )
                }
            }
        }
    }

    /** MobileBoardOverview.tsx:154-160: Try again clears the notice and re-attaches the board. */
    fun retryPlan() {
        _uiState.update { it.copy(planConflict = false, planFailed = false) }
        client.reload(_uiState.value.boardId)
    }

    /** RN MobileBoardRescue.tsx:64-82: interrupts the active run for one active board member. */
    fun stopMember(memberId: String, clientOverride: BoardRescueClient? = null) {
        val activeClient = clientOverride ?: rescueClient ?: return
        val snapshot = _uiState.value
        if (!snapshot.isReady || !snapshot.canWrite) return
        val row = snapshot.rescueRows.firstOrNull { it.memberId == memberId } ?: return
        val runId = row.activeRunId
        if (!row.canStop || runId == null) return
        val threadId = row.threadId
        _uiState.update {
            it.copy(
                rescue = it.rescue.copy(
                    inFlightActions = it.rescue.inFlightActions + (memberId to BoardRescueAction.STOP),
                    pendingForceStop = if (it.rescue.pendingForceStop?.memberId == memberId) null else it.rescue.pendingForceStop,
                ),
            )
        }
        viewModelScope.launch {
            val result = try {
                activeClient.stop(threadId, runId)
            } catch (cancelled: CancellationException) {
                _uiState.update { it.copy(rescue = it.rescue.copy(inFlightActions = it.rescue.inFlightActions - memberId)) }
                throw cancelled
            } catch (error: Exception) {
                BoardRescueResult.Failure(error.message?.takeIf { it.isNotEmpty() } ?: error.toString())
            }
            _uiState.update { current ->
                val nextInFlight = current.rescue.inFlightActions - memberId
                val nextAlert = when (result) {
                    is BoardRescueResult.Ok -> current.rescue.alert
                    is BoardRescueResult.Failure -> BoardRescueAlert(
                        action = BoardRescueAction.STOP,
                        message = rescueFailureMessage(result.message),
                    )
                }
                current.copy(rescue = current.rescue.copy(inFlightActions = nextInFlight, alert = nextAlert))
            }
        }
    }

    /** RN MobileBoardRescue.tsx:83-111: opens destructive confirmation before force-stopping a member's run. */
    fun requestForceStopMember(memberId: String) {
        val snapshot = _uiState.value
        if (!snapshot.isReady || !snapshot.canWrite) return
        val row = snapshot.rescueRows.firstOrNull { it.memberId == memberId } ?: return
        val runId = row.activeRunId
        if (!row.canForceStop || runId == null) return
        _uiState.update {
            it.copy(
                rescue = it.rescue.copy(
                    pendingForceStop = BoardRescueForceStopConfirmation(
                        memberId = memberId,
                        threadId = row.threadId,
                        runId = runId,
                    ),
                ),
            )
        }
    }

    fun dismissForceStopConfirmation() {
        _uiState.update { it.copy(rescue = it.rescue.copy(pendingForceStop = null)) }
    }

    /** RN MobileBoardRescue.tsx:99-109: executes forceStop after confirmation and surfaces failure alerts. */
    fun confirmForceStopMember(clientOverride: BoardRescueClient? = null) {
        val snapshot = _uiState.value
        val pending = snapshot.rescue.pendingForceStop ?: return
        val activeClient = clientOverride ?: rescueClient
        val row = snapshot.rescueRows.firstOrNull { it.memberId == pending.memberId }
        val eligible = activeClient != null &&
            snapshot.isReady &&
            snapshot.canWrite &&
            row != null &&
            row.canForceStop &&
            row.activeRunId == pending.runId
        if (!eligible) {
            _uiState.update { it.copy(rescue = it.rescue.copy(pendingForceStop = null)) }
            return
        }
        _uiState.update {
            it.copy(
                rescue = it.rescue.copy(
                    pendingForceStop = null,
                    inFlightActions = it.rescue.inFlightActions + (pending.memberId to BoardRescueAction.FORCE_STOP),
                ),
            )
        }
        viewModelScope.launch {
            val result = try {
                activeClient!!.forceStop(pending.threadId, pending.runId)
            } catch (cancelled: CancellationException) {
                _uiState.update { it.copy(rescue = it.rescue.copy(inFlightActions = it.rescue.inFlightActions - pending.memberId)) }
                throw cancelled
            } catch (error: Exception) {
                BoardRescueResult.Failure(error.message?.takeIf { it.isNotEmpty() } ?: error.toString())
            }
            _uiState.update { current ->
                val nextInFlight = current.rescue.inFlightActions - pending.memberId
                val nextAlert = when (result) {
                    is BoardRescueResult.Ok -> current.rescue.alert
                    is BoardRescueResult.Failure -> BoardRescueAlert(
                        action = BoardRescueAction.FORCE_STOP,
                        message = rescueFailureMessage(result.message),
                    )
                }
                current.copy(rescue = current.rescue.copy(inFlightActions = nextInFlight, alert = nextAlert))
            }
        }
    }

    fun dismissRescueAlert() {
        _uiState.update { it.copy(rescue = it.rescue.copy(alert = null)) }
    }
}
