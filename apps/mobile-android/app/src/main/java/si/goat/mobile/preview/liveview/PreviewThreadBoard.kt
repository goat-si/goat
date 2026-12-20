package si.goat.mobile.preview.liveview

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.features.threads.board.BOARD_CHANNEL_MAIN
import si.goat.mobile.features.threads.board.BOARD_PLAN_CONFLICT_CODE
import si.goat.mobile.features.threads.board.BoardAuthor
import si.goat.mobile.features.threads.board.BoardChannel
import si.goat.mobile.features.threads.board.BoardEvent
import si.goat.mobile.features.threads.board.BoardEventKind
import si.goat.mobile.features.threads.board.BoardGoal
import si.goat.mobile.features.threads.board.BoardMemberOrigin
import si.goat.mobile.features.threads.board.BoardMemberStatus
import si.goat.mobile.features.threads.board.BoardMembership
import si.goat.mobile.features.threads.board.BoardOutcome
import si.goat.mobile.features.threads.board.BoardOutcomeStatus
import si.goat.mobile.features.threads.board.BoardPlanInput
import si.goat.mobile.features.threads.board.BoardPlanView
import si.goat.mobile.features.threads.board.BoardPostInput
import si.goat.mobile.features.threads.board.BoardPostKind
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.BoardRescueClient
import si.goat.mobile.features.threads.board.BoardRescueResult
import si.goat.mobile.features.threads.board.BoardWriteResult
import si.goat.mobile.features.threads.board.ThreadBoardClient
import si.goat.mobile.features.threads.board.ThreadBoardViewModel
import si.goat.mobile.features.threads.board.advanceBoardReceipt
import si.goat.mobile.features.threads.board.boardNeedsYouCount
import si.goat.mobile.features.threads.board.projectBoardAttention
import si.goat.mobile.features.liveview.overlay.Wave11FBoardBinding
import si.goat.mobile.features.liveview.overlay.Wave11FBoardSummary

/**
 * In-memory [Wave11FBoardBinding] for [PREVIEW_WAVE11F_THREAD_ID] (`thread-m3b`).
 *
 * Provides a demo plan, 2 active members (one with an active run so Stop and Force stop are enabled),
 * a Needs-you ask, receipts, live summary counts, writable [ThreadBoardClient], and [BoardRescueClient].
 */
internal class PreviewThreadBoardBinding : Wave11FBoardBinding {

    private data class Snapshot(
        val events: List<BoardEvent>,
        val receipts: Map<String, BoardReceiptState>,
        val memberships: List<BoardMembership>,
        val channels: List<BoardChannel>,
        val threadTitles: Map<String, String>,
        val plan: BoardPlanView,
        val activeRunIds: Map<String, String>,
    ) {
        val activeCount: Int get() = memberships.count { it.active }
        val needsYou: Int get() = boardNeedsYouCount(projectBoardAttention(events, receipts), events, memberships)
        fun toSummary(): Wave11FBoardSummary = Wave11FBoardSummary(needsYou = needsYou, active = activeCount)
    }

    override val boardId: String = DEMO_BOARD_ID
    override val canWrite: Boolean = true

    private val lock = Any()
    private val connectedViewModels = LinkedHashSet<ThreadBoardViewModel>()
    private val seenPostRequestIds = LinkedHashSet<String>()
    private var nextSeq = 4L

    private var current: Snapshot = buildInitialSnapshot()
    private val _summary = MutableStateFlow(current.toSummary())
    override val summary: StateFlow<Wave11FBoardSummary> = _summary.asStateFlow()

    override val client: ThreadBoardClient = object : ThreadBoardClient {
        override suspend fun ack(
            boardId: String,
            eventId: String,
            state: BoardReceiptState,
        ): BoardWriteResult {
            if (boardId != this@PreviewThreadBoardBinding.boardId) {
                return BoardWriteResult.Refused("not_found")
            }
            val updated = synchronized(lock) {
                val advanced = advanceBoardReceipt(current.receipts[eventId], state)
                current = current.copy(receipts = current.receipts + (eventId to advanced))
                _summary.value = current.toSummary()
                current
            }
            broadcast(updated)
            return BoardWriteResult.Ok
        }

        override suspend fun post(
            boardId: String,
            input: BoardPostInput,
            clientRequestId: String,
        ): BoardWriteResult {
            if (boardId != this@PreviewThreadBoardBinding.boardId) {
                return BoardWriteResult.Refused("not_found")
            }
            val updated: Snapshot? = synchronized(lock) {
                if (!seenPostRequestIds.add(clientRequestId)) {
                    return@synchronized null
                }
                val seq = nextSeq++
                val eventId = "evt-m3b-$seq"
                val kind = when (input.kind) {
                    BoardPostKind.INSTRUCTION -> BoardEventKind.INSTRUCTION
                    BoardPostKind.ANSWER -> BoardEventKind.ANSWER
                }
                val event = BoardEvent(
                    seq = seq,
                    eventId = eventId,
                    author = BoardAuthor.Person,
                    kind = kind,
                    text = input.text.trim(),
                    urgent = input.urgent,
                    rootEventId = input.replyTo ?: eventId,
                    replyTo = input.replyTo,
                    channel = input.channel ?: BOARD_CHANNEL_MAIN,
                    createdAtMs = DEMO_BOARD_BASE_EPOCH_MS + seq * 10_000L,
                )
                current = current.copy(
                    events = current.events + event,
                    receipts = current.receipts + (eventId to BoardReceiptState.POSTED),
                )
                _summary.value = current.toSummary()
                current
            }
            if (updated != null) {
                broadcast(updated)
            }
            return BoardWriteResult.Ok
        }

        override suspend fun updatePlan(
            boardId: String,
            input: BoardPlanInput,
        ): BoardWriteResult {
            if (boardId != this@PreviewThreadBoardBinding.boardId) {
                return BoardWriteResult.Refused("not_found")
            }
            val updated: Snapshot? = synchronized(lock) {
                if (input.expectedRevision != current.plan.revision) {
                    return@synchronized null
                }
                val existingById = current.plan.outcomes.associateBy { it.id }
                val nextOutcomes = input.outcomes.mapIndexed { index, item ->
                    val prior = existingById[item.id]
                    BoardOutcome(
                        id = item.id,
                        text = item.text,
                        index = index,
                        status = prior?.status ?: BoardOutcomeStatus.WAITING,
                        latestSeq = prior?.latestSeq,
                        channel = item.channel,
                        members = item.members,
                        hostNames = prior?.hostNames ?: emptyList(),
                    )
                }
                current = current.copy(
                    plan = current.plan.copy(
                        goal = input.goal,
                        revision = current.plan.revision + 1L,
                        outcomes = nextOutcomes,
                    ),
                )
                current
            }
            if (updated == null) {
                return BoardWriteResult.Refused(BOARD_PLAN_CONFLICT_CODE)
            }
            broadcast(updated)
            return BoardWriteResult.Ok
        }

        override fun reload(boardId: String) {
            if (boardId != this@PreviewThreadBoardBinding.boardId) return
            val snap = synchronized(lock) { current }
            broadcast(snap)
        }
    }

    override val rescueClient: BoardRescueClient = object : BoardRescueClient {
        override suspend fun stop(threadId: String, runId: String): BoardRescueResult =
            clearActiveRun(threadId, runId)

        override suspend fun forceStop(threadId: String, runId: String): BoardRescueResult =
            clearActiveRun(threadId, runId)
    }

    override fun connect(viewModel: ThreadBoardViewModel): AutoCloseable {
        val snap = synchronized(lock) {
            connectedViewModels.add(viewModel)
            current
        }
        applyTo(viewModel, snap)
        return AutoCloseable {
            synchronized(lock) { connectedViewModels.remove(viewModel) }
        }
    }

    private fun clearActiveRun(threadId: String, runId: String): BoardRescueResult {
        val updated = synchronized(lock) {
            val existingRun = current.activeRunIds[threadId]
            if (existingRun == null || existingRun != runId) {
                return@synchronized current
            }
            val nextRuns = current.activeRunIds - threadId
            val nextMemberships = current.memberships.map { member ->
                if (member.threadKey == threadId || member.memberId == threadId) {
                    member.copy(status = BoardMemberStatus.WAITING)
                } else {
                    member
                }
            }
            current = current.copy(
                activeRunIds = nextRuns,
                memberships = nextMemberships,
            )
            _summary.value = current.toSummary()
            current
        }
        broadcast(updated)
        return BoardRescueResult.Ok
    }

    private fun broadcast(snapshot: Snapshot) {
        val targets = synchronized(lock) { connectedViewModels.toList() }
        targets.forEach { vm -> applyTo(vm, snapshot) }
    }

    private fun applyTo(viewModel: ThreadBoardViewModel, snapshot: Snapshot) {
        viewModel.applySnapshot(
            events = snapshot.events,
            receipts = snapshot.receipts,
            memberships = snapshot.memberships,
            activeCount = snapshot.activeCount,
            channels = snapshot.channels,
            threadTitles = snapshot.threadTitles,
            plan = snapshot.plan,
            activeRunIds = snapshot.activeRunIds,
            forceStopAllowed = true,
            threadForceStopSupported = true,
        )
        viewModel.applyRescueContext(
            activeRunIds = snapshot.activeRunIds,
            forceStopAllowed = true,
            threadForceStopSupported = true,
            threadTitles = snapshot.threadTitles,
        )
    }

    private fun buildInitialSnapshot(): Snapshot {
        val memberships = listOf(
            BoardMembership(
                memberId = PREVIEW_WAVE11F_THREAD_ID,
                active = true,
                threadKey = PREVIEW_WAVE11F_THREAD_ID,
                origin = BoardMemberOrigin.OWNER,
                alias = "owner",
                hostName = PREVIEW_DEVICE_HOST_ID,
                channels = listOf(BOARD_CHANNEL_MAIN),
                status = BoardMemberStatus.WORKING,
                lastReadSeq = 3L,
            ),
            BoardMembership(
                memberId = PREVIEW_CHILD_THREAD_ID,
                active = true,
                threadKey = PREVIEW_CHILD_THREAD_ID,
                origin = BoardMemberOrigin.IMPLICIT_CHILD,
                alias = "android-qa",
                hostName = PREVIEW_DEVICE_HOST_ID,
                channels = listOf(BOARD_CHANNEL_MAIN),
                status = BoardMemberStatus.WAITING,
                lastReadSeq = 2L,
            ),
        )
        val events = listOf(
            BoardEvent(
                seq = 1L,
                eventId = "evt-m3b-1",
                author = BoardAuthor.Member(PREVIEW_WAVE11F_THREAD_ID),
                kind = BoardEventKind.PROGRESS,
                text = "Mounted Wave 11F preview services for Android.",
                channel = BOARD_CHANNEL_MAIN,
                createdAtMs = DEMO_BOARD_BASE_EPOCH_MS + 10_000L,
            ),
            BoardEvent(
                seq = 2L,
                eventId = DEMO_ASK_EVENT_ID,
                author = BoardAuthor.Member(PREVIEW_CHILD_THREAD_ID),
                kind = BoardEventKind.ASK,
                text = "Confirm goat-dev on lidge before capturing preview screenshots?",
                channel = BOARD_CHANNEL_MAIN,
                createdAtMs = DEMO_BOARD_BASE_EPOCH_MS + 20_000L,
            ),
            BoardEvent(
                seq = 3L,
                eventId = "evt-m3b-3",
                author = BoardAuthor.Member(PREVIEW_WAVE11F_THREAD_ID),
                kind = BoardEventKind.PROGRESS,
                text = "Streaming 2 browser tabs and goat-dev preview frames.",
                channel = BOARD_CHANNEL_MAIN,
                createdAtMs = DEMO_BOARD_BASE_EPOCH_MS + 30_000L,
            ),
        )
        val receipts = mapOf(
            "evt-m3b-1" to BoardReceiptState.READ,
            DEMO_ASK_EVENT_ID to BoardReceiptState.POSTED,
            "evt-m3b-3" to BoardReceiptState.ACCEPTED,
        )
        val plan = BoardPlanView(
            goal = BoardGoal(
                title = "Verify Wave 11F Android surfaces",
                line = "Confirm live browser, device preview, board, find, and voice in Preview mode.",
            ),
            revision = 1L,
            readOnly = false,
            tombstoned = false,
            outcomes = listOf(
                BoardOutcome(
                    id = "out-1",
                    text = "Stream 2 browser tabs and goat-dev emulator frames",
                    index = 0,
                    status = BoardOutcomeStatus.WORKING,
                    latestSeq = 3L,
                    channel = BOARD_CHANNEL_MAIN,
                    members = listOf(PREVIEW_WAVE11F_THREAD_ID),
                    hostNames = listOf(PREVIEW_DEVICE_HOST_ID),
                ),
                BoardOutcome(
                    id = "out-2",
                    text = "Confirm lidge emulator screenshots with QA",
                    index = 1,
                    status = BoardOutcomeStatus.NEEDS_YOU,
                    latestSeq = 2L,
                    channel = BOARD_CHANNEL_MAIN,
                    members = listOf(PREVIEW_CHILD_THREAD_ID),
                    hostNames = listOf(PREVIEW_DEVICE_HOST_ID),
                ),
                BoardOutcome(
                    id = "out-3",
                    text = "Keep non-demo threads free of preview data",
                    index = 2,
                    status = BoardOutcomeStatus.DONE,
                    latestSeq = 1L,
                    channel = BOARD_CHANNEL_MAIN,
                    members = listOf(PREVIEW_WAVE11F_THREAD_ID),
                    hostNames = listOf(PREVIEW_DEVICE_HOST_ID),
                ),
            ),
        )
        val threadTitles = mapOf(
            PREVIEW_WAVE11F_THREAD_ID to "M3-B Android 4-screen interactive MVP",
            PREVIEW_CHILD_THREAD_ID to "Android preview verification",
        )
        return Snapshot(
            events = events,
            receipts = receipts,
            memberships = memberships,
            channels = listOf(BoardChannel(BOARD_CHANNEL_MAIN, DEMO_BOARD_BASE_EPOCH_MS)),
            threadTitles = threadTitles,
            plan = plan,
            activeRunIds = mapOf(PREVIEW_WAVE11F_THREAD_ID to DEMO_ACTIVE_RUN_ID),
        )
    }

    internal companion object {
        const val DEMO_BOARD_ID = "board-m3b"
        const val DEMO_ASK_EVENT_ID = "evt-m3b-2"
        const val DEMO_ACTIVE_RUN_ID = "run-m3b-1"
        private const val DEMO_BOARD_BASE_EPOCH_MS = 1_700_000_800_000L
    }
}
