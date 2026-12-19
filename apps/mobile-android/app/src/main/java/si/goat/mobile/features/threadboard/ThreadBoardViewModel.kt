package si.goat.mobile.features.threadboard

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.wave11f.Wave11FText

data class ThreadBoardUiState(
    val boardId: String,
    val canWrite: Boolean = true,
    val threadId: String? = null,
    val loadState: ThreadBoardLoadState = ThreadBoardLoadState.Ready,
    val events: List<BoardEvent> = emptyList(),
    val receipts: Map<String, BoardReceiptState> = emptyMap(),
    val memberships: List<BoardMembership> = emptyList(),
    val activeCount: Int = 0,
    val channel: String = BOARD_CHANNEL_ALL,
    val resolvingRoots: Set<String> = emptySet(),
    val steer: BoardSteerState = BoardSteerState(),
    /** Thread titles keyed by thread key, for member labels (MobileBoardSteer.tsx:60-65 `titles[threadKey]`). */
    val threadTitles: Map<String, String> = emptyMap(),
    val errorMessage: Wave11FText? = null,
    val channelRecords: List<BoardChannel> = emptyList(),
    val plan: BoardPlanView = BoardPlanView(),
    val outcomesExpanded: Boolean = false,
    val outcomeDraft: String = "",
    val planSaving: Boolean = false,
    val planConflict: Boolean = false,
    val planFailed: Boolean = false,
    val hasRescueClient: Boolean = false,
    /** Active run id per member thread key (RN MobileBoardRescue.tsx:42-45 `shell?.runtime?.activeRunId`). */
    val activeRunIds: Map<String, String> = emptyMap(),
    /** Viewer permission for `orchestration.forceStopThread` (RN MobileBoardRescue.tsx:28-30). */
    val forceStopAllowed: Boolean = false,
    /** Host capability `environment.capabilities.threadForceStop` (RN MobileBoardRescue.tsx:47). */
    val threadForceStopSupported: Boolean = false,
    val rescue: BoardRescueState = BoardRescueState(),
) {
    /** MobileBoardOverview.tsx:76: three outcomes until expanded. */
    val visibleOutcomes: List<BoardOutcome>
        get() = visibleBoardOutcomes(plan.outcomes, outcomesExpanded)

    val showsAllOutcomesButton: Boolean
        get() = !outcomesExpanded && plan.outcomes.size > 3

    /** MobileBoardOverview.tsx:104: the add-outcome row shows only on a writable board the viewer can operate. */
    val showsAddOutcome: Boolean
        get() = writable

    val canAddOutcome: Boolean
        get() = showsAddOutcome && !planSaving && outcomeDraft.isNotBlank()

    val planConflictMessage: Wave11FText?
        get() = if (planConflict) BOARD_PLAN_CONFLICT_MESSAGE else null

    val showsPlanTryAgain: Boolean
        get() = planConflict || planFailed

    /** MobileBoardOverview.tsx:28: Members lists active rows only. */
    val activeMembers: List<BoardMembership>
        get() = memberships.filter { it.active }.distinctBy { it.memberId }

    val activeMemberIds: List<String>
        get() = memberships.filter { it.active }.map { it.memberId }.distinct()

    val recipient: BoardSteerRecipient
        get() = steerRecipient(steer, activeMemberIds)

    /** The member a send goes to now, or null (none active, or the picked member left). */
    val selectedMemberId: String?
        get() = (recipient as? BoardSteerRecipient.Member)?.memberId

    val draft: String
        get() = steerDraft(steer, recipient)

    val sending: Boolean
        get() = steer.pending != null

    val canSend: Boolean
        get() = writable && !steer.held && !sending && selectedMemberId != null && draft.isNotBlank()

    /** RN MobileBoardSteer.tsx:157-163 / N5-210: Hold/Resume is disabled when the board is not writable. */
    val canToggleHold: Boolean
        get() = writable

    /** RN shows Try again for the selected member's failed attempt while nothing is in flight (MobileBoardSteer.tsx:176-183). */
    val showsTryAgain: Boolean
        get() = selectedMemberId?.let { steer.failed.containsKey(it) } == true && !sending

    val departedNotice: Wave11FText?
        get() = (recipient as? BoardSteerRecipient.Departed)?.let { boardSteerDepartedNotice(memberName(it.memberId)) }

    /** Writes need the viewer's permission and a board that is not read-only (RN MobileBoardHost.tsx:124,140). */
    val writable: Boolean
        get() = canWrite && !plan.isReadOnly

    fun memberName(memberId: String): String =
        boardMemberDisplay(memberId, threadTitles[memberships.firstOrNull { it.memberId == memberId }?.threadKey ?: memberId])

    val attention: List<BoardAttentionItem>
        get() = projectBoardAttention(events, receipts)

    val liveAttention: List<BoardAttentionItem>
        get() = attention.filter { !isBoardAttentionItemStale(it, events, memberships) }

    val staleAttention: List<BoardAttentionItem>
        get() = attention.filter { isBoardAttentionItemStale(it, events, memberships) }

    val needsYou: Int
        get() = boardNeedsYouCount(attention, events, memberships)

    val timeline: List<BoardEvent>
        get() = boardEventsForChannel(events, channel)

    val channels: List<String>
        get() = boardChannels(channelRecords)

    val menuSubtitle: List<Wave11FText>
        get() = boardMenuSubtitle(needsYou, activeCount)

    /** RN MobileBoardHost.tsx:47: remote machine node id decoded from a goat2-remote thread id. */
    val remoteNodeId: String?
        get() = threadId?.let(::decodeRemoteMachineThreadId)?.nodeId

    val isLoading: Boolean
        get() = loadState is ThreadBoardLoadState.Loading

    val isLoadError: Boolean
        get() = loadState is ThreadBoardLoadState.Error

    val isReady: Boolean
        get() = loadState is ThreadBoardLoadState.Ready

    /** RN MobileBoardHost.tsx:48-51: remote_outdated and not_available copy for remote boards. */
    val remoteFailureMessage: Wave11FText?
        get() = (loadState as? ThreadBoardLoadState.Error)?.let { boardRemoteFailureMessage(remoteNodeId, it.code) }

    /** RN MobileBoardHost.tsx:52: available while ready, or after an error for a known/remote-failed board. */
    val isBoardAvailable: Boolean
        get() = when (val load = loadState) {
            ThreadBoardLoadState.Ready -> true
            is ThreadBoardLoadState.Error -> load.boardKnown || remoteFailureMessage != null
            ThreadBoardLoadState.Loading -> false
        }

    /** RN MobileBoardHost.tsx:103-113: sheet shows Try again when not loading and no snapshot is ready. */
    val showsLoadRetry: Boolean
        get() = loadState is ThreadBoardLoadState.Error

    /** RN MobileBoardRescue.tsx:38-118: active member rows for Manage live work. */
    val rescueRows: List<BoardRescueMemberRow>
        get() = projectBoardRescueRows(
            memberships = memberships,
            remoteNodeId = remoteNodeId,
            threadTitles = threadTitles,
            activeRunIds = activeRunIds,
            forceStopAllowed = forceStopAllowed,
            threadForceStopSupported = threadForceStopSupported,
            inFlightActions = rescue.inFlightActions,
        )

    /**
     * RN MobileBoardHost.tsx:149-151: Manage live work mounts when the board is ready and the viewer can operate
     * the thread (`canWrite`, independent of `plan.isReadOnly`), and on Android only when a rescue client is supplied.
     */
    /**
     * RN MobileBoardHost.tsx:149-151. [canOpenThread] is whether the host screen can open a member's thread (RN
     * MobileBoardRescue.tsx:54-63 always can); without it "Open thread" would only close the sheet, so the section
     * stays hidden (pass 7 N8-401).
     */
    fun showsRescueSection(hasExternalRescueClient: Boolean = false, canOpenThread: Boolean = true): Boolean =
        isReady && canWrite && canOpenThread && (hasRescueClient || hasExternalRescueClient)

    val showsRescueSection: Boolean
        get() = showsRescueSection(hasExternalRescueClient = false)
}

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

    fun selectChannel(channel: String) {
        _uiState.update { it.copy(channel = channel) }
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
