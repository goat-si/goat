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
        ).withRebuiltProjection(),
    )
    val uiState: StateFlow<ThreadBoardUiState> = _uiState.asStateFlow()

    private val _planEditor = MutableStateFlow<ThreadBoardPlanEditor?>(null)

    /** The open plan editor. It lives here so that a rotation keeps what was typed. */
    val planEditor: StateFlow<ThreadBoardPlanEditor?> = _planEditor.asStateFlow()

    fun openPlanEditor() {
        val state = _uiState.value
        if (!state.isReady || !state.writable || _planEditor.value != null) return
        _planEditor.value = ThreadBoardPlanEditor(state.boardId, client, viewModelScope, newRequestId).also { it.load() }
    }

    fun closePlanEditor() {
        _planEditor.value = null
    }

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
        val dedupedEvents = deduplicateAndSortBoardEvents(events)
        val dedupedMembers = deduplicateBoardMemberships(memberships)
        val dedupedChannels = deduplicateBoardChannels(channels)
        val dedupedPlan = plan.copy(outcomes = deduplicateBoardOutcomes(plan.outcomes))
        val validChannelNames = boardChannels(dedupedChannels)
        _uiState.update { current ->
            val nextChannel = if (current.channel != BOARD_CHANNEL_ALL && current.channel !in validChannelNames) {
                BOARD_CHANNEL_ALL
            } else {
                current.channel
            }
            val updated = current.copy(
                loadState = ThreadBoardLoadState.Ready,
                events = dedupedEvents,
                receipts = receipts,
                memberships = dedupedMembers,
                activeCount = activeCount,
                channel = nextChannel,
                channelRecords = dedupedChannels,
                threadTitles = threadTitles,
                plan = dedupedPlan,
                activeRunIds = activeRunIds ?: current.activeRunIds,
                forceStopAllowed = forceStopAllowed ?: current.forceStopAllowed,
                threadForceStopSupported = threadForceStopSupported ?: current.threadForceStopSupported,
            ).withRebuiltProjection()
            val prunedRescue = pruneStaleForceStopConfirmation(updated.rescue, updated.rescueRows)
            if (prunedRescue == updated.rescue) updated else updated.copy(rescue = prunedRescue).withRebuiltProjection()
        }
    }

    /**
     * Incrementally inserts or replaces a single live [BoardEvent] using O(1) indexed lookup,
     * refusing updates while [ThreadBoardUiState.loadState] is not [ThreadBoardLoadState.Ready]
     * (matching iOS `d7e132d533` C-Gate P1 failed-refresh isolation).
     */
    fun upsertEvent(event: BoardEvent, isResolved: Boolean = false) {
        _uiState.update { current ->
            if (!current.isReady) return@update current
            val proj = current.resolvedProjection
            val existingIdx = proj.eventIndexById[event.eventId]
            val nextEvents = when {
                existingIdx != null -> {
                    val existing = proj.sortedEvents[existingIdx]
                    if (existing.seq == event.seq) {
                        ArrayList(proj.sortedEvents).also { it[existingIdx] = event }
                    } else {
                        val copy = ArrayList<BoardEvent>(proj.sortedEvents.size)
                        for (i in proj.sortedEvents.indices) if (i != existingIdx) copy.add(proj.sortedEvents[i])
                        insertEventAscending(copy, event)
                        copy
                    }
                }
                proj.sortedEvents.isEmpty() || event.seq >= proj.sortedEvents.last().seq -> {
                    ArrayList<BoardEvent>(proj.sortedEvents.size + 1).apply {
                        addAll(proj.sortedEvents)
                        add(event)
                    }
                }
                else -> {
                    ArrayList<BoardEvent>(proj.sortedEvents.size + 1).apply {
                        addAll(proj.sortedEvents)
                        insertEventAscending(this, event)
                    }
                }
            }
            val nextReceipts = if (isResolved) {
                val adv = advanceBoardReceipt(current.receipts[event.eventId], BoardReceiptState.RESOLVED)
                if (current.receipts[event.eventId] == adv) current.receipts else current.receipts + (event.eventId to adv)
            } else {
                current.receipts
            }
            current.copy(events = nextEvents, receipts = nextReceipts).withRebuiltProjection()
        }
    }

    private fun insertEventAscending(target: MutableList<BoardEvent>, event: BoardEvent) {
        var lo = 0
        var hi = target.size
        while (lo < hi) {
            val mid = (lo + hi) ushr 1
            if (target[mid].seq <= event.seq) lo = mid + 1 else hi = mid
        }
        target.add(lo, event)
    }

    fun showMoreMembers() {
        _uiState.update { current ->
            val next = (current.memberVisibleLimit + BOARD_MEMBER_PAGE_SIZE)
                .coerceAtMost(current.activeMembers.size.coerceAtLeast(BOARD_DEFAULT_VISIBLE_MEMBERS))
            if (next == current.memberVisibleLimit) current
            else current.copy(memberVisibleLimit = next).withRebuiltProjection()
        }
    }

    fun showAllMembers() {
        _uiState.update { current ->
            val total = current.activeMembers.size.coerceAtLeast(BOARD_DEFAULT_VISIBLE_MEMBERS)
            if (current.memberVisibleLimit >= total) current
            else current.copy(memberVisibleLimit = total).withRebuiltProjection()
        }
    }

    fun showFewerMembers() {
        _uiState.update { current ->
            if (current.memberVisibleLimit == BOARD_DEFAULT_VISIBLE_MEMBERS) current
            else current.copy(memberVisibleLimit = BOARD_DEFAULT_VISIBLE_MEMBERS).withRebuiltProjection()
        }
    }

    fun showMoreRecipients() {
        _uiState.update { current ->
            val next = (current.recipientVisibleLimit + BOARD_RECIPIENT_PAGE_SIZE)
                .coerceAtMost(current.activeMemberIds.size.coerceAtLeast(BOARD_DEFAULT_VISIBLE_RECIPIENTS))
            if (next == current.recipientVisibleLimit) current
            else current.copy(recipientVisibleLimit = next).withRebuiltProjection()
        }
    }

    fun loadEarlierActivity() {
        _uiState.update { current ->
            val next = (current.activityVisibleLimit + BOARD_ACTIVITY_PAGE_SIZE)
                .coerceAtMost(current.timeline.size.coerceAtLeast(BOARD_DEFAULT_VISIBLE_ACTIVITY))
            if (next == current.activityVisibleLimit) current
            else current.copy(activityVisibleLimit = next).withRebuiltProjection()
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
            ).withRebuiltProjection()
            val prunedRescue = pruneStaleForceStopConfirmation(updated.rescue, updated.rescueRows)
            if (prunedRescue == updated.rescue) updated else updated.copy(rescue = prunedRescue).withRebuiltProjection()
        }
    }

    fun applyReceipt(eventId: String, state: BoardReceiptState) {
        _uiState.update { current ->
            val advanced = advanceBoardReceipt(current.receipts[eventId], state)
            if (current.receipts[eventId] == advanced) {
                current
            } else {
                current.copy(receipts = current.receipts + (eventId to advanced)).withRebuiltProjection()
            }
        }
    }

    /** RN MobileBoardHost.tsx:77-80: switching channels clears any active jump/highlight. */
    fun selectChannel(channel: String) {
        _uiState.update {
            it.copy(
                channel = channel,
                activityVisibleLimit = BOARD_DEFAULT_VISIBLE_ACTIVITY,
                jumpedEventSeq = null,
                highlightedEventSeq = null,
            ).withRebuiltProjection()
        }
    }

    /** RN MobileBoardHost.tsx:81-85 & MobileBoardTimeline.tsx:28-47: switch channel if needed, expand window, arm scroll & highlight. */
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
            val targetTimelineSize = if (resolved.channel == BOARD_CHANNEL_ALL) {
                current.events.size
            } else {
                current.events.count { (it.channel?.takeIf(String::isNotEmpty) ?: BOARD_CHANNEL_MAIN) == resolved.channel }
            }
            val neededWindow = resolved.timelineIndex?.let { idx ->
                val fromEnd = targetTimelineSize - idx
                maxOf(current.activityVisibleLimit, fromEnd, BOARD_DEFAULT_VISIBLE_ACTIVITY)
            } ?: current.activityVisibleLimit
            current.copy(
                channel = resolved.channel,
                activityVisibleLimit = neededWindow,
                jumpedEventSeq = seq,
                jumpNonce = current.jumpNonce + 1,
                highlightedEventSeq = if (!reduceMotion && !resolved.isMissing) seq else null,
            ).withRebuiltProjection()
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
            val nextSteer = editSteerDraft(state.steer, memberId, text)
            val updated = state.copy(steer = nextSteer)
            if (nextSteer.target != state.steer.target) updated.withRebuiltProjection() else updated
        }
    }

    fun selectMember(memberId: String) {
        _uiState.update { state ->
            if (memberId !in state.resolvedProjection.activeMemberIdSet) return@update state
            state.copy(steer = pickSteerTarget(state.steer, memberId, state.activeMemberIds)).withRebuiltProjection()
        }
    }

    fun toggleHold() {
        _uiState.update { state ->
            if (!state.canToggleHold) return@update state
            state.copy(steer = state.steer.copy(held = !state.steer.held))
        }
    }

    fun toggleUrgent() {
        _uiState.update { state ->
            if (!state.writable) return@update state
            state.copy(steer = state.steer.copy(urgent = !state.steer.urgent))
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
        val eventIds = staleItems.flatMap { item -> item.entries.map { it.eventId } }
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
        val urgent = snapshot.steer.urgent
        viewModelScope.launch {
            val ok = try {
                client.post(
                    snapshot.boardId,
                    BoardPostInput(
                        kind = BoardPostKind.INSTRUCTION,
                        text = attempt.text,
                        to = listOf(attempt.memberId),
                        urgent = urgent,
                    ),
                    attempt.clientRequestId,
                ) is BoardWriteResult.Ok
            } catch (cancelled: CancellationException) {
                _uiState.update { it.copy(steer = finishSteerSend(it.steer, attempt, ok = false)) }
                throw cancelled
            } catch (_: Exception) {
                false
            }
            _uiState.update { current ->
                val finished = finishSteerSend(current.steer, attempt, ok)
                current.copy(steer = if (ok) finished.copy(urgent = false) else finished)
            }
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
     * On a stale revision the outcome is added once more to the plan that won. When that is refused too the person
     * reloads; any other refusal or a thrown call is a failure.
     */
    fun addOutcome() {
        val snapshot = _uiState.value
        if (!snapshot.canAddOutcome) return
        val input = boardPlanWithOutcome(snapshot.plan, newRequestId(), snapshot.outcomeDraft)
        _uiState.update { it.copy(planSaving = true) }
        viewModelScope.launch {
            val result = try {
                val first = client.updatePlan(snapshot.boardId, input)
                val latest = if (first is BoardWriteResult.Refused && first.code == BOARD_PLAN_CONFLICT_CODE) {
                    client.readPlan(snapshot.boardId)
                } else {
                    null
                }
                if (latest == null) first
                else client.updatePlan(snapshot.boardId, boardPlanWithOutcome(latest, input.outcomes.last().id, snapshot.outcomeDraft))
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
        val row = snapshot.resolvedProjection.rescueRowByMemberId[memberId] ?: return
        val runId = row.activeRunId
        if (!row.canStop || runId == null) return
        val threadId = row.threadId
        _uiState.update {
            it.copy(
                rescue = it.rescue.copy(
                    inFlightActions = it.rescue.inFlightActions + (memberId to BoardRescueAction.STOP),
                    pendingForceStop = if (it.rescue.pendingForceStop?.memberId == memberId) null else it.rescue.pendingForceStop,
                ),
            ).withRebuiltProjection()
        }
        viewModelScope.launch {
            val result = try {
                activeClient.stop(threadId, runId)
            } catch (cancelled: CancellationException) {
                _uiState.update {
                    it.copy(rescue = it.rescue.copy(inFlightActions = it.rescue.inFlightActions - memberId))
                        .withRebuiltProjection()
                }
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
                    .withRebuiltProjection()
            }
        }
    }

    /** RN MobileBoardRescue.tsx:83-111: opens destructive confirmation before force-stopping a member's run. */
    fun requestForceStopMember(memberId: String) {
        val snapshot = _uiState.value
        if (!snapshot.isReady || !snapshot.canWrite) return
        val row = snapshot.resolvedProjection.rescueRowByMemberId[memberId] ?: return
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
        val row = snapshot.resolvedProjection.rescueRowByMemberId[pending.memberId]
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
            ).withRebuiltProjection()
        }
        viewModelScope.launch {
            val result = try {
                activeClient!!.forceStop(pending.threadId, pending.runId)
            } catch (cancelled: CancellationException) {
                _uiState.update {
                    it.copy(rescue = it.rescue.copy(inFlightActions = it.rescue.inFlightActions - pending.memberId))
                        .withRebuiltProjection()
                }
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
                    .withRebuiltProjection()
            }
        }
    }

    fun dismissRescueAlert() {
        _uiState.update { it.copy(rescue = it.rescue.copy(alert = null)) }
    }
}
