package si.goat.mobile.features.liveview.overlay

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.copyWhileShared
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.liveview.LiveViewHostRpc
import java.util.Locale
import java.util.UUID
import si.goat.mobile.features.threads.board.BOARD_PLAN_CONFLICT_CODE
import si.goat.mobile.features.threads.board.BoardChannel
import si.goat.mobile.features.threads.board.BoardEvent
import si.goat.mobile.features.threads.board.BoardMembership
import si.goat.mobile.features.threads.board.BoardPlanInput
import si.goat.mobile.features.threads.board.BoardPlanView
import si.goat.mobile.features.threads.board.BoardPostInput
import si.goat.mobile.features.threads.board.BoardPostKind
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.BoardRescueClient
import si.goat.mobile.features.threads.board.BoardRescueResult
import si.goat.mobile.features.threads.board.BoardSummaryMeta
import si.goat.mobile.features.threads.board.BoardWriteResult
import si.goat.mobile.features.threads.board.MobileWireBoardProjector
import si.goat.mobile.features.threads.board.ProjectedBoardUpdate
import si.goat.mobile.features.threads.board.ThreadBoardClient
import si.goat.mobile.features.threads.board.ThreadBoardViewModel
import si.goat.mobile.features.threads.board.advanceBoardReceipt
import si.goat.mobile.features.threads.board.boardNeedsYouCount
import si.goat.mobile.features.threads.board.projectBoardAttention
import java.util.concurrent.ConcurrentHashMap

private const val BOARD_RECONCILE_INTERVAL_MS = 4_000L
internal const val BOARD_SYNTHETIC_ACTIVE_RUN_ID = "__board_active_run__"

/**
 * Live `PAR-04` + `RS-9` [Wave11FBoardBinding] wired to `subscribe_board`, `unsubscribe_board`,
 * `board_action`, and Rust `mobile_wire_ffi` (`MobileWireBoardProjector.projectBoardReadResult` /
 * `projectBoardUpdate`).
 */
internal class RustProjectedThreadBoardBinding(
    override val boardId: String,
    private val coreClient: GoatCoreClient,
    private val target: Wave11FRemoteTarget,
    initialSummary: BoardSummaryMeta? = null,
    private val canWriteOverride: Boolean = true,
) : Wave11FBoardBinding {
    private data class Snapshot(
        val epoch: String? = null,
        val highWater: Long = 0L,
        val events: List<BoardEvent> = emptyList(),
        val receipts: Map<String, BoardReceiptState> = emptyMap(),
        val memberships: List<BoardMembership> = emptyList(),
        val channels: List<BoardChannel> = emptyList(),
        val plan: BoardPlanView = BoardPlanView(),
        val activeCount: Int = 0,
    ) {
        fun summary(): Wave11FBoardSummary {
            val attention = projectBoardAttention(events, receipts)
            return Wave11FBoardSummary(
                needsYou = boardNeedsYouCount(attention, events, memberships),
                active = activeCount.coerceAtLeast(memberships.count { it.active }),
            )
        }
    }

    private val liveRpc: LiveViewHostRpc? get() = coreClient as? LiveViewHostRpc
    private val lock = Any()
    private val eventIndexById = HashMap<String, Int>()
    private val memberIndexById = HashMap<String, Int>()
    private var snapshot = Snapshot(
        epoch = initialSummary?.epoch,
        highWater = initialSummary?.highWater ?: 0L,
        plan = BoardPlanView(
            readOnly = initialSummary?.readOnly ?: false,
            tombstoned = initialSummary?.tombstoned ?: false,
        ),
        activeCount = initialSummary?.activeMemberCount ?: 0,
    )
    @Volatile
    private var lastPushFrameAtMs: Long = 0L
    private val connectedViewModels = ConcurrentHashMap.newKeySet<ThreadBoardViewModel>()
    private val activeScopes = ConcurrentHashMap.newKeySet<CoroutineScope>()

    override val canWrite: Boolean
        get() = canWriteOverride && synchronized(lock) { !snapshot.plan.readOnly && !snapshot.plan.tombstoned }

    private val _summary = MutableStateFlow(snapshot.summary())
    override val summary: StateFlow<Wave11FBoardSummary> = _summary.asStateFlow()

    private fun rebuildSnapshotIndexesLocked() {
        eventIndexById.clear()
        for ((idx, ev) in snapshot.events.withIndex()) eventIndexById[ev.eventId] = idx
        memberIndexById.clear()
        for ((idx, m) in snapshot.memberships.withIndex()) memberIndexById[m.memberId] = idx
    }

    private fun upsertEventInSnapshotLocked(incoming: BoardEvent): List<BoardEvent> {
        val current = snapshot.events
        val existingIdx = eventIndexById[incoming.eventId]
        return when {
            existingIdx != null && existingIdx < current.size && current[existingIdx].eventId == incoming.eventId -> {
                if (current[existingIdx].seq == incoming.seq) {
                    ArrayList(current).also { it[existingIdx] = incoming }
                } else {
                    val copy = ArrayList<BoardEvent>(current.size)
                    for (i in current.indices) if (i != existingIdx) copy.add(current[i])
                    insertBoardEventAscending(copy, incoming)
                    eventIndexById.clear()
                    for ((idx, ev) in copy.withIndex()) eventIndexById[ev.eventId] = idx
                    copy
                }
            }
            current.isEmpty() || incoming.seq >= current.last().seq -> {
                ArrayList<BoardEvent>(current.size + 1).apply {
                    addAll(current)
                    add(incoming)
                    eventIndexById[incoming.eventId] = lastIndex
                }
            }
            else -> {
                ArrayList<BoardEvent>(current.size + 1).apply {
                    addAll(current)
                    insertBoardEventAscending(this, incoming)
                    eventIndexById.clear()
                    for ((idx, ev) in withIndex()) eventIndexById[ev.eventId] = idx
                }
            }
        }
    }

    private fun upsertMemberInSnapshotLocked(incoming: BoardMembership): List<BoardMembership> {
        val current = snapshot.memberships
        val existingIdx = memberIndexById[incoming.memberId]
        return if (existingIdx != null && existingIdx < current.size && current[existingIdx].memberId == incoming.memberId) {
            ArrayList(current).also { it[existingIdx] = incoming }
        } else {
            ArrayList<BoardMembership>(current.size + 1).apply {
                addAll(current)
                add(incoming)
                memberIndexById[incoming.memberId] = lastIndex
            }
        }
    }

    private fun insertBoardEventAscending(target: MutableList<BoardEvent>, event: BoardEvent) {
        var lo = 0
        var hi = target.size
        while (lo < hi) {
            val mid = (lo + hi) ushr 1
            if (target[mid].seq <= event.seq) lo = mid + 1 else hi = mid
        }
        target.add(lo, event)
    }

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun boardActionParams(actionBody: JSONObject): JSONObject = JSONObject().apply {
        put("action", actionBody)
        target.machineRefJson?.let { put("machine", it) }
    }

    private fun extractActionResult(rawJson: String): JSONObject {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        val boardAction = root.optJSONObject("boardAction")
            ?: root.optJSONObject("value")?.optJSONObject("boardAction")
            ?: root
        return boardAction.optJSONObject("result") ?: boardAction
    }

    internal val remoteMachineNodeId: String? get() = target.remoteNodeId

    private fun mapFailureToRefused(failure: CoreValueResult.Failure): BoardWriteResult.Refused {
        val errCode = failure.errorCode?.trim()?.lowercase(Locale.US).orEmpty()
        val lower = failure.message.lowercase(Locale.US)
        val code = when {
            errCode == BOARD_PLAN_CONFLICT_CODE || lower.contains("plan_conflict") -> BOARD_PLAN_CONFLICT_CODE
            errCode in setOf("forbidden", "permission_denied", "not_authorized") ||
                lower.contains("forbidden") || lower.contains("permission_denied") || lower.contains("not_authorized") -> "forbidden"
            errCode in setOf("read_only", "tombstoned") ||
                lower.contains("read_only") || lower.contains("tombstoned") -> "read_only"
            else -> "unavailable"
        }
        return BoardWriteResult.Refused(code = code, message = failure.message)
    }

    override val client: ThreadBoardClient = object : ThreadBoardClient {
        override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState): BoardWriteResult {
            val rpc = liveRpc ?: return BoardWriteResult.Refused("unavailable", "Host is not connected.")
            val action = JSONObject()
                .put("action", "ack")
                .put("input", JSONObject().put("boardId", boardId).put("eventId", eventId).put("state", state.name.lowercase(Locale.US)))
            return when (val res = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(action), freshCid())) {
                is CoreValueResult.Success -> {
                    synchronized(lock) {
                        val adv = advanceBoardReceipt(snapshot.receipts[eventId], state)
                        snapshot = snapshot.copy(receipts = snapshot.receipts + (eventId to adv))
                    }
                    pushSnapshotToViewModels()
                    BoardWriteResult.Ok
                }
                is CoreValueResult.Failure -> mapFailureToRefused(res)
            }
        }

        override suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String): BoardWriteResult {
            val rpc = liveRpc ?: return BoardWriteResult.Refused("unavailable", "Host is not connected.")
            val wireInput = JSONObject().apply {
                put("boardId", boardId)
                put("kind", if (input.kind == BoardPostKind.ANSWER) "answer" else "instruction")
                put("text", input.text)
                if (input.to.isNotEmpty()) put("to", JSONArray(input.to))
                input.replyTo?.takeIf { it.isNotBlank() }?.let { put("replyTo", it) }
                if (input.urgent) put("urgent", true)
                put("clientRequestId", clientRequestId)
                input.channel?.takeIf { it.isNotBlank() }?.let { put("channel", it) }
                input.outcomeId?.takeIf { it.isNotBlank() }?.let { put("outcomeId", it) }
            }
            val action = JSONObject().put("action", "post").put("input", wireInput)
            return when (val res = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(action), clientRequestId)) {
                is CoreValueResult.Success -> {
                    extractActionResult(res.value).optJSONObject("event")
                        ?.let(MobileWireBoardProjector::decodeEvent)
                        ?.let { posted ->
                            synchronized(lock) {
                                val nextEvents = upsertEventInSnapshotLocked(posted)
                                snapshot = snapshot.copy(events = nextEvents, highWater = maxOf(snapshot.highWater, posted.seq))
                            }
                            pushIncrementalEventToViewModels(posted, isResolved = false)
                        }
                    BoardWriteResult.Ok
                }
                is CoreValueResult.Failure -> mapFailureToRefused(res)
            }
        }

        override suspend fun updatePlan(boardId: String, input: BoardPlanInput): BoardWriteResult {
            val rpc = liveRpc ?: return BoardWriteResult.Refused("unavailable", "Host is not connected.")
            val outcomesArr = JSONArray().apply {
                for (o in input.outcomes) {
                    put(JSONObject().apply {
                        put("id", o.id)
                        put("text", o.text)
                        o.channel?.takeIf { it.isNotBlank() }?.let { put("channel", it) }
                        if (o.members.isNotEmpty()) put("members", JSONArray(o.members))
                    })
                }
            }
            val wireInput = JSONObject().apply {
                put("boardId", boardId)
                put("expectedRevision", input.expectedRevision)
                input.goal?.let { g -> put("goal", JSONObject().put("title", g.title).put("line", g.line)) }
                put("outcomes", outcomesArr)
            }
            val action = JSONObject().put("action", "plan_update").put("input", wireInput)
            return when (val res = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(action), freshCid())) {
                is CoreValueResult.Success -> {
                    extractActionResult(res.value).optJSONObject("plan")?.let { updatedPlan ->
                        synchronized(lock) {
                            snapshot = snapshot.copy(
                                plan = MobileWireBoardProjector.decodePlan(
                                    updatedPlan,
                                    readOnly = snapshot.plan.readOnly,
                                    tombstoned = snapshot.plan.tombstoned,
                                ),
                            )
                        }
                        pushSnapshotToViewModels()
                    }
                    BoardWriteResult.Ok
                }
                is CoreValueResult.Failure -> mapFailureToRefused(res)
            }
        }

        override suspend fun readPlan(boardId: String): BoardPlanView? {
            val rpc = liveRpc ?: return null
            val action = JSONObject().put("action", "plan_read").put("input", JSONObject().put("boardId", boardId))
            val answer = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(action), freshCid())
                as? CoreValueResult.Success ?: return null
            val result = extractActionResult(answer.value)
            val plan = result.optJSONObject("plan") ?: result.takeIf { it.has("revision") } ?: return null
            return MobileWireBoardProjector.decodePlan(plan, snapshot.plan.readOnly, snapshot.plan.tombstoned)
        }

        override fun reload(boardId: String) {
            val scope = activeScopes.firstOrNull() ?: return
            scope.launch { loadAndSubscribe(connectedViewModels.copyWhileShared()) }
        }
    }

    override val rescueClient: BoardRescueClient = object : BoardRescueClient {
        override suspend fun stop(threadId: String, runId: String): BoardRescueResult {
            val rawOrRemote = if (target.remoteNodeId != null && !threadId.startsWith("goat2-remote:")) {
                si.goat.mobile.features.threads.board.encodeRemoteMachineThreadId(target.remoteNodeId, threadId)
            } else {
                threadId
            }
            val scopedKey = target.transportEnvironmentId?.let { coreClient.threadKey(it, rawOrRemote) } ?: rawOrRemote
            return when (val res = coreClient.stopThreadRun(scopedKey)) {
                si.goat.mobile.core.auth.CoreActionResult.Accepted -> BoardRescueResult.Ok
                is si.goat.mobile.core.auth.CoreActionResult.QueuedOffline -> BoardRescueResult.Ok
                is si.goat.mobile.core.auth.CoreActionResult.Unavailable -> BoardRescueResult.Failure(res.reason)
                is si.goat.mobile.core.auth.CoreActionResult.Rejected -> BoardRescueResult.Failure(res.message)
            }
        }

        override suspend fun forceStop(threadId: String, runId: String): BoardRescueResult {
            val decoded = decodeWave11FRemoteTarget(
                threadId = threadId,
                fallbackEnvironmentId = target.transportEnvironmentId,
                hosts = coreClient.workspace.value.hosts,
            )
            val remoteHostNodeId = decoded.remoteNodeId ?: target.remoteNodeId
            val transportEnv = decoded.transportEnvironmentId ?: target.transportEnvironmentId
            val wireRunId = runId.trim().takeIf { it.isNotEmpty() && it != BOARD_SYNTHETIC_ACTIVE_RUN_ID }
            val rpc = liveRpc
            if (rpc != null) {
                val cid = freshCid()
                val params = si.goat.mobile.core.rpc.LiveGoatCoreClientActions.buildForceStopOrchestrationParams(
                    rawThreadId = decoded.rawThreadId,
                    runId = wireRunId,
                    reason = null,
                    remoteHostNodeId = remoteHostNodeId,
                    clientRequestId = cid,
                )
                return when (
                    val res = rpc.performLiveViewRpc(
                        transportEnv,
                        si.goat.mobile.core.rpc.LiveGoatCoreClientActions.METHOD_ORCHESTRATION_CHANGE,
                        params,
                        cid,
                    )
                ) {
                    is CoreValueResult.Success -> BoardRescueResult.Ok
                    is CoreValueResult.Failure -> BoardRescueResult.Failure(res.message)
                }
            }
            val forceClient = coreClient as? si.goat.mobile.features.threads.detail.ThreadForceStopClient
                ?: return BoardRescueResult.Failure("Force stop is not supported on this host.")
            val rawOrRemote = if (remoteHostNodeId != null && !threadId.startsWith("goat2-remote:")) {
                si.goat.mobile.features.threads.board.encodeRemoteMachineThreadId(remoteHostNodeId, decoded.rawThreadId)
            } else {
                threadId
            }
            val scopedKey = transportEnv?.let { coreClient.threadKey(it, rawOrRemote) } ?: rawOrRemote
            return when (val res = forceClient.forceStopThreadRun(scopedKey, runId = wireRunId)) {
                si.goat.mobile.core.auth.CoreActionResult.Accepted -> BoardRescueResult.Ok
                is si.goat.mobile.core.auth.CoreActionResult.QueuedOffline -> BoardRescueResult.Ok
                is si.goat.mobile.core.auth.CoreActionResult.Unavailable -> BoardRescueResult.Failure(res.reason)
                is si.goat.mobile.core.auth.CoreActionResult.Rejected -> BoardRescueResult.Failure(res.message)
            }
        }
    }

    fun onBoardUpdateFrame(rawJson: String) {
        val update = MobileWireBoardProjector.projectBoardUpdate(
            rawJson = rawJson,
            expectedMachineNodeId = target.remoteNodeId,
            enforceMachineScope = true,
        ) ?: return
        applyProjectedUpdate(update)
    }

    internal fun applyProjectedUpdate(update: ProjectedBoardUpdate) {
        if (update.boardId.isNotEmpty() && update.boardId != boardId) return
        if (update.machineNodeId != target.remoteNodeId) return
        lastPushFrameAtMs = System.currentTimeMillis()
        var needsReload = false
        var incrementalEvent: ProjectedBoardUpdate.Event? = null
        synchronized(lock) {
            when (update) {
                is ProjectedBoardUpdate.Event -> {
                    val nextEvents = upsertEventInSnapshotLocked(update.event)
                    val nextReceipts = if (update.isResolved) {
                        snapshot.receipts + (update.event.eventId to advanceBoardReceipt(snapshot.receipts[update.event.eventId], BoardReceiptState.RESOLVED))
                    } else {
                        snapshot.receipts
                    }
                    snapshot = snapshot.copy(
                        events = nextEvents,
                        receipts = nextReceipts,
                        highWater = maxOf(snapshot.highWater, update.event.seq),
                    )
                    incrementalEvent = update
                }
                is ProjectedBoardUpdate.Member -> {
                    val nextMembers = upsertMemberInSnapshotLocked(update.membership)
                    snapshot = snapshot.copy(memberships = nextMembers, activeCount = nextMembers.count { it.active })
                }
                is ProjectedBoardUpdate.Receipt -> {
                    val adv = advanceBoardReceipt(snapshot.receipts[update.eventId], update.state)
                    snapshot = snapshot.copy(receipts = snapshot.receipts + (update.eventId to adv))
                }
                is ProjectedBoardUpdate.Plan -> {
                    snapshot = snapshot.copy(
                        plan = update.plan.copy(
                            readOnly = snapshot.plan.readOnly || update.plan.readOnly,
                            tombstoned = snapshot.plan.tombstoned || update.plan.tombstoned,
                        ),
                    )
                }
                is ProjectedBoardUpdate.Channels -> {
                    snapshot = snapshot.copy(channels = update.channels)
                }
                is ProjectedBoardUpdate.Summary -> {
                    snapshot = snapshot.copy(
                        epoch = update.epoch ?: snapshot.epoch,
                        highWater = maxOf(snapshot.highWater, update.highWater ?: 0L),
                        activeCount = update.activeMemberCount ?: snapshot.activeCount,
                        plan = snapshot.plan.copy(
                            readOnly = update.readOnly ?: snapshot.plan.readOnly,
                            tombstoned = update.tombstoned ?: snapshot.plan.tombstoned,
                        ),
                    )
                }
                is ProjectedBoardUpdate.Resync -> {
                    if (update.currentEpoch != null && update.currentEpoch != snapshot.epoch) {
                        // Epoch changed: drop stale old-epoch events/receipts/highWater immediately
                        // so subsequent loadSnapshotOnce & subscribe_board never merge old-epoch state.
                        snapshot = snapshot.copy(
                            epoch = update.currentEpoch,
                            highWater = 0L,
                            events = emptyList(),
                            receipts = emptyMap(),
                        )
                        rebuildSnapshotIndexesLocked()
                    }
                    needsReload = update.requiresFullReload
                }
                is ProjectedBoardUpdate.Unknown -> Unit
            }
        }
        if (needsReload) {
            activeScopes.firstOrNull()?.launch { loadAndSubscribe(connectedViewModels.copyWhileShared()) }
        } else if (incrementalEvent != null) {
            val ev = incrementalEvent!!
            pushIncrementalEventToViewModels(ev.event, ev.isResolved)
        } else {
            pushSnapshotToViewModels()
        }
    }

    internal fun applySummaryMeta(meta: BoardSummaryMeta) {
        synchronized(lock) {
            snapshot = snapshot.copy(
                epoch = meta.epoch ?: snapshot.epoch,
                highWater = maxOf(snapshot.highWater, meta.highWater),
                activeCount = meta.activeMemberCount.coerceAtLeast(snapshot.memberships.count { it.active }),
                plan = snapshot.plan.copy(readOnly = meta.readOnly, tombstoned = meta.tombstoned),
            )
        }
        pushSnapshotToViewModels()
    }

    suspend fun loadSnapshotOnce(): Boolean {
        val rpc = liveRpc ?: return false
        val readAction = JSONObject().put("action", "read").put("input", JSONObject().put("boardId", boardId))
        val readRes = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(readAction), freshCid())
        if (readRes !is CoreValueResult.Success) {
            val errMsg = (readRes as? CoreValueResult.Failure)?.message ?: "Could not load board."
            connectedViewModels.forEach { it.applyError(message = errMsg, boardKnown = true) }
            return false
        }
        val readObj = extractActionResult(readRes.value)
        val projectedRead = MobileWireBoardProjector.projectBoardReadResult(readObj.toString())
        val existingSnap = synchronized(lock) { snapshot }
        val sameEpochAsExisting = projectedRead == null ||
            projectedRead.epoch == null ||
            existingSnap.epoch == null ||
            projectedRead.epoch == existingSnap.epoch

        val membersAction = JSONObject().put("action", "members").put("input", JSONObject().put("boardId", boardId).put("includeInactive", true))
        val membersRes = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(membersAction), freshCid())
        val memberships = if (membersRes is CoreValueResult.Success) {
            val mObj = extractActionResult(membersRes.value)
            MobileWireBoardProjector.decodeMemberships(mObj.optJSONArray("memberships") ?: mObj.optJSONArray("members"))
        } else if (sameEpochAsExisting && existingSnap.memberships.isNotEmpty()) {
            existingSnap.memberships
        } else {
            projectedRead?.members.orEmpty()
        }

        val planAction = JSONObject().put("action", "plan_read").put("input", JSONObject().put("boardId", boardId))
        val planRes = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(planAction), freshCid())
        val plan = if (planRes is CoreValueResult.Success) {
            val pObj = extractActionResult(planRes.value)
            MobileWireBoardProjector.decodePlan(pObj.optJSONObject("plan") ?: pObj, existingSnap.plan.readOnly, existingSnap.plan.tombstoned)
        } else if (sameEpochAsExisting) {
            existingSnap.plan
        } else {
            BoardPlanView(readOnly = existingSnap.plan.readOnly, tombstoned = existingSnap.plan.tombstoned)
        }

        val channelsAction = JSONObject().put("action", "channel").put("input", JSONObject().put("boardId", boardId).put("op", "list"))
        val channelsRes = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(channelsAction), freshCid())
        val channels = if (channelsRes is CoreValueResult.Success) {
            MobileWireBoardProjector.decodeChannels(extractActionResult(channelsRes.value).optJSONArray("channels"))
        } else if (sameEpochAsExisting) {
            existingSnap.channels
        } else {
            emptyList()
        }

        synchronized(lock) {
            val liveActive = memberships.count { it.active }
            val sameEpoch = projectedRead == null ||
                projectedRead.epoch == null ||
                snapshot.epoch == null ||
                projectedRead.epoch == snapshot.epoch
            val nextEvents = if (projectedRead != null) {
                if (sameEpoch) {
                    val newerPushEvents = snapshot.events.filter { it.seq > projectedRead.highWater }
                    val byId = LinkedHashMap<String, BoardEvent>(projectedRead.events.size + newerPushEvents.size)
                    for (ev in projectedRead.events) byId[ev.eventId] = ev
                    for (ev in newerPushEvents) byId[ev.eventId] = ev
                    byId.values.sortedBy { it.seq }
                } else {
                    projectedRead.events
                }
            } else {
                snapshot.events
            }
            val nextReceipts = if (projectedRead != null) {
                if (sameEpoch) {
                    val merged = LinkedHashMap<String, BoardReceiptState>(snapshot.receipts)
                    for ((evId, st) in projectedRead.receipts) {
                        merged[evId] = advanceBoardReceipt(merged[evId], st)
                    }
                    merged
                } else {
                    projectedRead.receipts
                }
            } else {
                snapshot.receipts
            }
            val nextHighWater = if (projectedRead != null && !sameEpoch) {
                maxOf(projectedRead.highWater, nextEvents.lastOrNull()?.seq ?: 0L)
            } else {
                maxOf(projectedRead?.highWater ?: 0L, nextEvents.lastOrNull()?.seq ?: 0L, snapshot.highWater)
            }
            snapshot = Snapshot(
                epoch = projectedRead?.epoch ?: snapshot.epoch,
                highWater = nextHighWater,
                events = nextEvents,
                receipts = nextReceipts,
                memberships = memberships,
                channels = channels,
                plan = plan.copy(
                    readOnly = snapshot.plan.readOnly || plan.readOnly,
                    tombstoned = snapshot.plan.tombstoned || plan.tombstoned,
                ),
                activeCount = if (memberships.isNotEmpty()) liveActive else existingSnap.activeCount,
            )
            rebuildSnapshotIndexesLocked()
        }
        pushSnapshotToViewModels()
        return true
    }

    private suspend fun subscribeBoardOnHost() {
        val rpc = liveRpc ?: return
        val current = synchronized(lock) { snapshot }
        val params = JSONObject().apply {
            put("boardId", boardId)
            put("v2", true)
            if (current.epoch != null && current.highWater > 0L) {
                put("afterSeq", current.highWater)
                put("epoch", current.epoch)
            }
            target.machineRefJson?.let { put("machine", it) }
        }
        val res = rpc.performLiveViewRpc(target.transportEnvironmentId, "subscribe_board", params, null)
        if (res is CoreValueResult.Success) {
            val root = runCatching { JSONObject(res.value) }.getOrNull()
            val subObj = root?.optJSONObject("boardSubscription")
                ?: root?.optJSONObject("value")?.optJSONObject("boardSubscription")
                ?: root
            MobileWireBoardProjector.decodeSummaryMeta(subObj?.optJSONObject("summary"))?.let(::applySummaryMeta)
        }
    }

    private suspend fun unsubscribeBoardOnHost() {
        val rpc = liveRpc ?: return
        val params = JSONObject().apply {
            put("boardId", boardId)
            target.machineRefJson?.let { put("machine", it) }
        }
        rpc.performLiveViewRpc(target.transportEnvironmentId, "unsubscribe_board", params, null)
    }

    private suspend fun loadAndSubscribe(targets: List<ThreadBoardViewModel>) {
        targets.forEach { it.applyLoading() }
        val ok = try {
            loadSnapshotOnce()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (t: Throwable) {
            targets.forEach { it.applyError(message = t.message ?: "Could not load board.", boardKnown = true) }
            false
        }
        if (ok) runCatching { subscribeBoardOnHost() }
    }

    private fun pushIncrementalEventToViewModels(event: BoardEvent, isResolved: Boolean) {
        val snap = synchronized(lock) { snapshot }
        _summary.value = snap.summary()
        for (vm in connectedViewModels) {
            if (vm.uiState.value.isReady) {
                vm.upsertEvent(event, isResolved = isResolved)
            }
        }
    }

    private fun pushSnapshotToViewModels() {
        val snap = synchronized(lock) { snapshot }
        _summary.value = snap.summary()
        val workspaceThreads = coreClient.workspace.value.threads
        val titles = HashMap<String, String>(workspaceThreads.size * 2)
        val runningThreadKeys = HashSet<String>()
        for (thread in workspaceThreads) {
            val parsed = HostScopedThreadId.parse(thread.id, thread.environmentId)
            titles[parsed.threadId] = thread.title
            if (thread.isRunning) {
                val envMatches = target.transportEnvironmentId == null ||
                    parsed.environmentId.isBlank() ||
                    parsed.environmentId == target.transportEnvironmentId
                if (envMatches) {
                    runningThreadKeys.add(parsed.threadId)
                    val decoded = decodeWave11FRemoteTarget(thread.id, fallbackEnvironmentId = thread.environmentId)
                    if (decoded.remoteNodeId == target.remoteNodeId) {
                        runningThreadKeys.add(decoded.rawThreadId)
                    }
                }
            }
        }
        val activeRunIds = buildMap {
            for (member in snap.memberships) {
                if (!member.active) continue
                val memberThreadId = si.goat.mobile.features.threads.board.resolveBoardMemberThreadId(
                    member.threadKey,
                    target.remoteNodeId,
                )
                if (memberThreadId in runningThreadKeys || member.threadKey in runningThreadKeys) {
                    put(memberThreadId, BOARD_SYNTHETIC_ACTIVE_RUN_ID)
                    put(member.threadKey, BOARD_SYNTHETIC_ACTIVE_RUN_ID)
                }
            }
        }
        val supportsForceStop = liveRpc != null ||
            coreClient is si.goat.mobile.features.threads.detail.ThreadForceStopClient
        for (vm in connectedViewModels) {
            vm.applySnapshot(
                events = snap.events,
                receipts = snap.receipts,
                memberships = snap.memberships,
                activeCount = snap.activeCount,
                channels = snap.channels,
                threadTitles = titles,
                plan = snap.plan,
                activeRunIds = activeRunIds,
                forceStopAllowed = canWrite,
                threadForceStopSupported = supportsForceStop,
            )
        }
    }

    override fun connect(viewModel: ThreadBoardViewModel): AutoCloseable {
        connectedViewModels.add(viewModel)
        val dispatcher = liveRpc?.liveViewDispatcher ?: Dispatchers.IO
        val connScope = CoroutineScope(SupervisorJob() + dispatcher)
        activeScopes.add(connScope)
        val job: Job = connScope.launch {
            loadAndSubscribe(listOf(viewModel))
            while (isActive && connectedViewModels.isNotEmpty()) {
                delay(BOARD_RECONCILE_INTERVAL_MS)
                if (System.currentTimeMillis() - lastPushFrameAtMs >= BOARD_RECONCILE_INTERVAL_MS) {
                    runCatching { loadSnapshotOnce() }
                }
            }
        }
        return AutoCloseable {
            connectedViewModels.remove(viewModel)
            activeScopes.remove(connScope)
            job.cancel()
            val cleanupScope = CoroutineScope(SupervisorJob() + dispatcher)
            cleanupScope.launch {
                try {
                    if (connectedViewModels.isEmpty()) runCatching { unsubscribeBoardOnHost() }
                } finally {
                    cleanupScope.cancel()
                }
            }
            connScope.cancel()
        }
    }
}
