package si.goat.mobile.features.threads.board

import si.goat.mobile.features.liveview.overlay.Wave11FText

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
    /** Active jump target (RN MobileBoardHost.tsx:39 `jumpSeq`), cleared on Back (U7-06), channel switch, or close. */
    val jumpedEventSeq: Long? = null,
    /** Monotonic jump counter (RN MobileBoardHost.tsx:40 `jumpNonce`) so repeat taps on the same `#seq` re-scroll. */
    val jumpNonce: Int = 0,
    /** Temporary highlighted event row (RN MobileBoardTimeline.tsx:26,43-47), cleared after 200ms or on Back. */
    val highlightedEventSeq: Long? = null,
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

    val hasActiveEventJump: Boolean
        get() = jumpedEventSeq != null || highlightedEventSeq != null

    /** RN MobileBoardTimeline.tsx:51: jumped seq not found in the current board events. */
    val isJumpedEventMissing: Boolean
        get() = jumpedEventSeq != null && events.none { it.seq == jumpedEventSeq }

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
     * RN MobileBoardHost.tsx:149-151: Manage live work mounts when ready, `canWrite`, `canOpenThread`,
     * and a rescue client is supplied (pass 7 N8-401).
     */
    fun showsRescueSection(hasExternalRescueClient: Boolean = false, canOpenThread: Boolean = true): Boolean =
        isReady && canWrite && canOpenThread && (hasRescueClient || hasExternalRescueClient)

    val showsRescueSection: Boolean
        get() = showsRescueSection(hasExternalRescueClient = false)
}
