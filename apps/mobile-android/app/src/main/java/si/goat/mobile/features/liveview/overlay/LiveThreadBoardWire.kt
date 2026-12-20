package si.goat.mobile.features.liveview.overlay

import java.net.URLDecoder
import java.nio.charset.StandardCharsets
import java.time.Instant
import java.time.OffsetDateTime
import java.util.Locale
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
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
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.liveview.LiveViewHostRpc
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

private const val REMOTE_PREFIX = "goat2-remote:"

internal data class Wave11FRemoteTarget(
    val transportEnvironmentId: String?,
    val rawThreadId: String,
    val remoteNodeId: String?,
    val remoteMachineName: String?,
    val machineRefJson: JSONObject?,
)

/**
 * Decodes `HostScopedThreadId` (`envId::threadId`) and `goat2-remote:<urlEncodedNodeId>:<rawThreadId>`
 * into the transport host ID, raw wire `threadId`, and optional `machine: { nodeId, name }`.
 */
internal fun decodeWave11FRemoteTarget(
    threadId: String,
    fallbackEnvironmentId: String? = null,
    hosts: List<HostConnectionSummary> = emptyList(),
): Wave11FRemoteTarget {
    val scoped = HostScopedThreadId.parse(threadId, fallbackEnvironmentId.orEmpty())
    val transportEnv = scoped.environmentId.ifBlank { fallbackEnvironmentId?.trim().orEmpty() }.ifBlank { null }
    val inner = scoped.threadId
    if (inner.startsWith(REMOTE_PREFIX)) {
        val rest = inner.removePrefix(REMOTE_PREFIX)
        val sep = rest.indexOf(':')
        if (sep > 0 && sep < rest.lastIndex) {
            val encodedNode = rest.substring(0, sep)
            val rawTid = rest.substring(sep + 1)
            val decodedNode = runCatching {
                URLDecoder.decode(encodedNode, StandardCharsets.UTF_8.name())
            }.getOrDefault(encodedNode).trim()
            if (decodedNode.isNotEmpty() && rawTid.isNotEmpty()) {
                val hostName = hosts.firstOrNull { it.id == decodedNode }?.name?.trim()?.ifEmpty { null }
                    ?: decodedNode
                val machineRef = JSONObject()
                    .put("nodeId", decodedNode)
                    .put("name", hostName)
                return Wave11FRemoteTarget(
                    transportEnvironmentId = transportEnv,
                    rawThreadId = rawTid,
                    remoteNodeId = decodedNode,
                    remoteMachineName = hostName,
                    machineRefJson = machineRef,
                )
            }
        }
    }
    return Wave11FRemoteTarget(
        transportEnvironmentId = transportEnv,
        rawThreadId = inner,
        remoteNodeId = null,
        remoteMachineName = null,
        machineRefJson = null,
    )
}

internal fun parseIsoTimestampMs(raw: String?): Long {
    if (raw.isNullOrBlank()) return 0L
    return runCatching { Instant.parse(raw).toEpochMilli() }.getOrElse {
        runCatching { OffsetDateTime.parse(raw).toInstant().toEpochMilli() }.getOrDefault(0L)
    }
}

/** Decodes Rust `BoardPrincipal` (`{"kind":"person"}` | `{"kind":"system"}` | `{"kind":"member","memberId":"..."}`). */
internal fun parseBoardPrincipal(authorObj: JSONObject?): BoardAuthor {
    if (authorObj == null) return BoardAuthor.System
    return when (authorObj.optString("kind", "").trim().lowercase(Locale.US)) {
        "person" -> BoardAuthor.Person
        "member" -> {
            val memberId = authorObj.optString("memberId", "").trim()
            if (memberId.isNotEmpty()) BoardAuthor.Member(memberId) else BoardAuthor.System
        }
        else -> BoardAuthor.System
    }
}

internal fun parseBoardEventKind(raw: String?): BoardEventKind = when (raw?.trim()?.lowercase(Locale.US)) {
    "instruction" -> BoardEventKind.INSTRUCTION
    "ask" -> BoardEventKind.ASK
    "answer" -> BoardEventKind.ANSWER
    "progress" -> BoardEventKind.PROGRESS
    "done" -> BoardEventKind.DONE
    "blocked" -> BoardEventKind.BLOCKED
    "emergency" -> BoardEventKind.EMERGENCY
    "decision_ref" -> BoardEventKind.DECISION_REF
    "system" -> BoardEventKind.SYSTEM
    else -> BoardEventKind.OTHER
}

internal fun parseBoardReceiptState(raw: String?): BoardReceiptState? = when (raw?.trim()?.lowercase(Locale.US)) {
    "posted" -> BoardReceiptState.POSTED
    "queued" -> BoardReceiptState.QUEUED
    "accepted" -> BoardReceiptState.ACCEPTED
    "read" -> BoardReceiptState.READ
    "resolved" -> BoardReceiptState.RESOLVED
    else -> null
}

internal fun parseBoardEventJson(obj: JSONObject): BoardEvent? {
    val eventId = obj.optString("eventId", "").trim()
    val seq = obj.optLong("seq", -1L)
    if (eventId.isEmpty() || seq < 0L) return null
    val author = parseBoardPrincipal(obj.optJSONObject("author"))
    val kind = parseBoardEventKind(obj.optString("kind", ""))
    val rootEventId = obj.optString("rootEventId", "").trim().ifEmpty { eventId }
    val replyTo = if (obj.isNull("replyTo")) null else obj.optString("replyTo", "").trim().ifEmpty { null }
    val channel = if (obj.isNull("channel")) null else obj.optString("channel", "").trim().ifEmpty { null }
    val createdAtMs = parseIsoTimestampMs(if (obj.isNull("createdAt")) null else obj.optString("createdAt", ""))
    return BoardEvent(
        seq = seq,
        eventId = eventId,
        author = author,
        kind = kind,
        text = obj.optString("text", ""),
        urgent = obj.optBoolean("urgent", false),
        rootEventId = rootEventId,
        replyTo = replyTo,
        channel = channel,
        createdAtMs = createdAtMs,
    )
}

internal fun parseBoardMembershipJson(obj: JSONObject): BoardMembership? {
    val memberId = obj.optString("memberId", "").trim()
    if (memberId.isEmpty()) return null
    val origin = when (obj.optString("origin", "").trim().lowercase(Locale.US)) {
        "owner" -> BoardMemberOrigin.OWNER
        "implicit_child" -> BoardMemberOrigin.IMPLICIT_CHILD
        else -> BoardMemberOrigin.EXPLICIT_JOIN
    }
    val status = when (obj.optString("status", "").trim().lowercase(Locale.US)) {
        "working" -> BoardMemberStatus.WORKING
        "waiting" -> BoardMemberStatus.WAITING
        "done" -> BoardMemberStatus.DONE
        "muted" -> BoardMemberStatus.MUTED
        else -> null
    }
    val channelsArr = obj.optJSONArray("channels")
    val channels = buildList(channelsArr?.length() ?: 0) {
        if (channelsArr != null) {
            for (i in 0 until channelsArr.length()) {
                channelsArr.optString(i, "").trim().takeIf { it.isNotEmpty() }?.let(::add)
            }
        }
    }
    return BoardMembership(
        memberId = memberId,
        active = obj.optBoolean("active", true),
        threadKey = obj.optString("threadKey", memberId).trim().ifEmpty { memberId },
        origin = origin,
        alias = if (obj.isNull("alias")) null else obj.optString("alias", "").trim().ifEmpty { null },
        hostName = if (obj.isNull("hostName")) null else obj.optString("hostName", "").trim().ifEmpty { null },
        channels = channels,
        status = status,
        muted = obj.optBoolean("muted", false),
        lastReadSeq = obj.optLong("lastReadSeq", 0L),
    )
}

internal fun parseBoardPlanJson(
    planObj: JSONObject?,
    readOnly: Boolean = false,
    tombstoned: Boolean = false,
): BoardPlanView {
    if (planObj == null) return BoardPlanView(readOnly = readOnly, tombstoned = tombstoned)
    val goalObj = planObj.optJSONObject("goal")
    val goal = goalObj?.let { g ->
        val title = g.optString("title", "").trim()
        val line = g.optString("line", "").trim()
        if (title.isNotEmpty() || line.isNotEmpty()) BoardGoal(title, line) else null
    }
    val outcomesArr = planObj.optJSONArray("outcomes")
    val outcomes = buildList(outcomesArr?.length() ?: 0) {
        if (outcomesArr != null) {
            for (i in 0 until outcomesArr.length()) {
                val o = outcomesArr.optJSONObject(i) ?: continue
                val id = o.optString("id", "").trim()
                val text = o.optString("text", "").trim()
                if (id.isEmpty() && text.isEmpty()) continue
                val status = when (o.optString("status", "").trim().lowercase(Locale.US)) {
                    "needs_you" -> BoardOutcomeStatus.NEEDS_YOU
                    "working" -> BoardOutcomeStatus.WORKING
                    "done" -> BoardOutcomeStatus.DONE
                    "waiting" -> BoardOutcomeStatus.WAITING
                    else -> null
                }
                val membersArr = o.optJSONArray("members")
                val members = buildList(membersArr?.length() ?: 0) {
                    if (membersArr != null) {
                        for (m in 0 until membersArr.length()) {
                            membersArr.optString(m, "").trim().takeIf { it.isNotEmpty() }?.let(::add)
                        }
                    }
                }
                val hostsArr = o.optJSONArray("hostNames")
                val hostNames = buildList(hostsArr?.length() ?: 0) {
                    if (hostsArr != null) {
                        for (h in 0 until hostsArr.length()) {
                            hostsArr.optString(h, "").trim().takeIf { it.isNotEmpty() }?.let(::add)
                        }
                    }
                }
                val latestSeq = if (o.has("latestSeq") && !o.isNull("latestSeq")) o.optLong("latestSeq") else null
                val channel = if (o.isNull("channel")) null else o.optString("channel", "").trim().ifEmpty { null }
                add(
                    BoardOutcome(
                        id = id.ifEmpty { "outcome-$i" },
                        text = text,
                        index = i,
                        status = status,
                        latestSeq = latestSeq,
                        channel = channel,
                        members = members,
                        hostNames = hostNames,
                    ),
                )
            }
        }
    }
    return BoardPlanView(
        goal = goal,
        revision = planObj.optLong("revision", 0L),
        readOnly = planObj.optBoolean("readOnly", readOnly),
        tombstoned = planObj.optBoolean("tombstoned", tombstoned),
        outcomes = outcomes,
    )
}

internal fun parseBoardChannelsJson(arr: JSONArray?): List<BoardChannel> {
    if (arr == null) return emptyList()
    return buildList(arr.length()) {
        for (i in 0 until arr.length()) {
            val c = arr.optJSONObject(i) ?: continue
            if (c.optBoolean("archived", false)) continue
            val name = c.optString("name", "").trim()
            if (name.isEmpty()) continue
            val createdAtMs = parseIsoTimestampMs(if (c.isNull("createdAt")) null else c.optString("createdAt", ""))
            add(BoardChannel(name = name, createdAtMs = createdAtMs))
        }
    }
}

internal fun parseBoardResolvedReceipts(readObj: JSONObject): Map<String, BoardReceiptState> {
    val map = LinkedHashMap<String, BoardReceiptState>()
    fun ingestArray(arr: JSONArray?, defaultState: BoardReceiptState) {
        if (arr == null) return
        for (i in 0 until arr.length()) {
            val obj = arr.optJSONObject(i)
            if (obj != null) {
                val eventId = obj.optString("eventId", "").trim()
                val state = parseBoardReceiptState(obj.optString("state", "")) ?: defaultState
                if (eventId.isNotEmpty()) {
                    map[eventId] = advanceBoardReceipt(map[eventId], state)
                }
            } else {
                val id = arr.optString(i, "").trim()
                if (id.isNotEmpty()) {
                    map[id] = advanceBoardReceipt(map[id], defaultState)
                }
            }
        }
    }
    ingestArray(readObj.optJSONArray("resolvedReceipts"), BoardReceiptState.RESOLVED)
    ingestArray(readObj.optJSONArray("receipts"), BoardReceiptState.READ)
    return map
}

internal data class LiveBoardSnapshotState(
    val boardId: String,
    val epoch: String? = null,
    val highWater: Long = 0L,
    val events: List<BoardEvent> = emptyList(),
    val receipts: Map<String, BoardReceiptState> = emptyMap(),
    val memberships: List<BoardMembership> = emptyList(),
    val channels: List<BoardChannel> = emptyList(),
    val plan: BoardPlanView = BoardPlanView(),
    val activeCount: Int = 0,
    val needsResync: Boolean = false,
) {
    fun summary(): Wave11FBoardSummary {
        val attention = projectBoardAttention(events, receipts)
        val needsYou = boardNeedsYouCount(attention, events, memberships)
        val active = activeCount.coerceAtLeast(memberships.count { it.active })
        return Wave11FBoardSummary(needsYou = needsYou, active = active)
    }
}

/**
 * Pure reducer for Rust `HostFrame::BoardUpdate` (`board_update` frames: `event`, `member`,
 * `receipt`, `plan`, `channels`, `summary`, `resync`) honoring `machine.nodeId` scoping.
 */
internal fun reduceBoardUpdateFrame(
    current: LiveBoardSnapshotState,
    frame: JSONObject,
    expectedMachineNodeId: String?,
): LiveBoardSnapshotState? {
    val frameBoardId = frame.optString("boardId", "").trim()
    if (frameBoardId.isNotEmpty() && frameBoardId != current.boardId) return null
    val frameMachineNodeId = frame.optJSONObject("machine")?.optString("nodeId", "")?.trim()?.ifEmpty { null }
    if (expectedMachineNodeId != null && frameMachineNodeId != null && frameMachineNodeId != expectedMachineNodeId) {
        return null
    }
    val update = frame.optJSONObject("update") ?: frame
    return when (update.optString("type", "").trim().lowercase(Locale.US)) {
        "event" -> {
            val event = update.optJSONObject("event")?.let(::parseBoardEventJson) ?: return current
            val nextEvents = (current.events.filterNot { it.eventId == event.eventId } + event).sortedBy { it.seq }
            current.copy(
                events = nextEvents,
                highWater = maxOf(current.highWater, event.seq),
                needsResync = false,
            )
        }
        "member" -> {
            val membership = update.optJSONObject("membership")?.let(::parseBoardMembershipJson) ?: return current
            val nextMembers = current.memberships.filterNot { it.memberId == membership.memberId } + membership
            current.copy(
                memberships = nextMembers,
                activeCount = nextMembers.count { it.active },
                needsResync = false,
            )
        }
        "receipt" -> {
            val receiptObj = update.optJSONObject("receipt") ?: return current
            val eventId = receiptObj.optString("eventId", "").trim()
            val state = parseBoardReceiptState(receiptObj.optString("state", "")) ?: return current
            if (eventId.isEmpty()) return current
            val advanced = advanceBoardReceipt(current.receipts[eventId], state)
            current.copy(receipts = current.receipts + (eventId to advanced), needsResync = false)
        }
        "plan" -> {
            val planObj = update.optJSONObject("plan") ?: return current
            current.copy(
                plan = parseBoardPlanJson(
                    planObj,
                    readOnly = current.plan.readOnly,
                    tombstoned = current.plan.tombstoned,
                ),
                needsResync = false,
            )
        }
        "channels" -> {
            val channels = parseBoardChannelsJson(update.optJSONArray("channels"))
            current.copy(channels = channels, needsResync = false)
        }
        "summary" -> {
            val summaryObj = update.optJSONObject("summary") ?: return current
            val active = summaryObj.optInt("activeMemberCount", current.activeCount)
            val tombstoned = summaryObj.optBoolean("tombstoned", current.plan.tombstoned)
            val readOnly = summaryObj.optBoolean("readOnly", current.plan.readOnly)
            current.copy(
                activeCount = active,
                plan = current.plan.copy(readOnly = readOnly, tombstoned = tombstoned),
                needsResync = false,
            )
        }
        "resync" -> current.copy(needsResync = true)
        else -> current
    }
}

/**
 * Parsed subset of Rust `BoardSummary` (`crates/goat2-contracts/src/board.rs:835-857`), carrying
 * authoritative `readOnly`, `tombstoned`, and `activeMemberCount` flags that `BoardPlan` omits.
 */
internal data class ParsedBoardSummaryMeta(
    val boardId: String,
    val epoch: String? = null,
    val highWater: Long = 0L,
    val activeMemberCount: Int = 0,
    val readOnly: Boolean = false,
    val tombstoned: Boolean = false,
)

internal fun parseBoardSummaryMeta(obj: JSONObject?): ParsedBoardSummaryMeta? {
    if (obj == null) return null
    val boardId = obj.optString("boardId", "").trim()
    if (boardId.isEmpty()) return null
    val epoch = if (obj.isNull("epoch")) null else obj.optString("epoch", "").trim().ifEmpty { null }
    return ParsedBoardSummaryMeta(
        boardId = boardId,
        epoch = epoch,
        highWater = obj.optLong("highWater", 0L).coerceAtLeast(0L),
        activeMemberCount = obj.optInt("activeMemberCount", 0).coerceAtLeast(0),
        readOnly = obj.optBoolean("readOnly", false),
        tombstoned = obj.optBoolean("tombstoned", false),
    )
}

private const val BOARD_FALLBACK_RECONCILE_INTERVAL_MS = 4_000L

/**
 * Live [Wave11FBoardBinding] wired to Rust `subscribe_board`, `unsubscribe_board`, `board_action`,
 * and `board_update` frames (`P0-12` & `S2-02`).
 */
internal class LiveThreadBoardBinding(
    override val boardId: String,
    private val coreClient: GoatCoreClient,
    private val target: Wave11FRemoteTarget,
    initialSummary: ParsedBoardSummaryMeta? = null,
    private val canWriteOverride: Boolean = true,
) : Wave11FBoardBinding {
    private val liveRpc: LiveViewHostRpc? get() = coreClient as? LiveViewHostRpc
    private val lock = Any()
    private var snapshot = LiveBoardSnapshotState(
        boardId = boardId,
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

    private fun mapFailureToRefused(message: String): BoardWriteResult.Refused {
        val lower = message.lowercase(Locale.US)
        val code = when {
            lower.contains("plan_conflict") -> BOARD_PLAN_CONFLICT_CODE
            lower.contains("forbidden") || lower.contains("permission_denied") || lower.contains("not_authorized") -> "forbidden"
            lower.contains("read_only") || lower.contains("tombstoned") -> "read_only"
            else -> "unavailable"
        }
        return BoardWriteResult.Refused(code = code, message = message)
    }

    override val client: ThreadBoardClient = object : ThreadBoardClient {
        override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState): BoardWriteResult {
            val rpc = liveRpc ?: return BoardWriteResult.Refused("unavailable", "Host is not connected.")
            val input = JSONObject()
                .put("boardId", boardId)
                .put("eventId", eventId)
                .put("state", state.name.lowercase(Locale.US))
            val action = JSONObject()
                .put("action", "ack")
                .put("input", input)
            return when (val res = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(action), freshCid())) {
                is CoreValueResult.Success -> {
                    synchronized(lock) {
                        val adv = advanceBoardReceipt(snapshot.receipts[eventId], state)
                        snapshot = snapshot.copy(receipts = snapshot.receipts + (eventId to adv))
                    }
                    pushSnapshotToViewModels()
                    BoardWriteResult.Ok
                }
                is CoreValueResult.Failure -> mapFailureToRefused(res.message)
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
            val action = JSONObject()
                .put("action", "post")
                .put("input", wireInput)
            return when (val res = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(action), clientRequestId)) {
                is CoreValueResult.Success -> {
                    val resultObj = extractActionResult(res.value)
                    resultObj.optJSONObject("event")?.let(::parseBoardEventJson)?.let { posted ->
                        synchronized(lock) {
                            val nextEvents = (snapshot.events.filterNot { it.eventId == posted.eventId } + posted).sortedBy { it.seq }
                            snapshot = snapshot.copy(events = nextEvents, highWater = maxOf(snapshot.highWater, posted.seq))
                        }
                        pushSnapshotToViewModels()
                    }
                    BoardWriteResult.Ok
                }
                is CoreValueResult.Failure -> mapFailureToRefused(res.message)
            }
        }

        override suspend fun updatePlan(boardId: String, input: BoardPlanInput): BoardWriteResult {
            val rpc = liveRpc ?: return BoardWriteResult.Refused("unavailable", "Host is not connected.")
            val outcomesArr = JSONArray().apply {
                for (o in input.outcomes) {
                    put(
                        JSONObject().apply {
                            put("id", o.id)
                            put("text", o.text)
                            o.channel?.takeIf { it.isNotBlank() }?.let { put("channel", it) }
                            if (o.members.isNotEmpty()) put("members", JSONArray(o.members))
                        },
                    )
                }
            }
            val wireInput = JSONObject().apply {
                put("boardId", boardId)
                put("expectedRevision", input.expectedRevision)
                input.goal?.let { g ->
                    put("goal", JSONObject().put("title", g.title).put("line", g.line))
                }
                put("outcomes", outcomesArr)
            }
            val action = JSONObject()
                .put("action", "plan_update")
                .put("input", wireInput)
            return when (val res = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(action), freshCid())) {
                is CoreValueResult.Success -> {
                    val resultObj = extractActionResult(res.value)
                    val updatedPlan = resultObj.optJSONObject("plan")
                    if (updatedPlan != null) {
                        synchronized(lock) {
                            snapshot = snapshot.copy(
                                plan = parseBoardPlanJson(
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
                is CoreValueResult.Failure -> mapFailureToRefused(res.message)
            }
        }

        override fun reload(boardId: String) {
            val scope = activeScopes.firstOrNull() ?: return
            scope.launch { loadAndSubscribe(connectedViewModels.toList()) }
        }
    }

    override val rescueClient: BoardRescueClient = object : BoardRescueClient {
        override suspend fun stop(threadId: String, runId: String): BoardRescueResult {
            // Preserve `goat2-remote:<encodedNodeId>:` routing for remote-machine boards (P2 #1).
            val rawOrRemoteThreadId = if (target.remoteNodeId != null && !threadId.startsWith("goat2-remote:")) {
                "goat2-remote:${java.net.URLEncoder.encode(target.remoteNodeId, "UTF-8").replace("+", "%20")}:$threadId"
            } else {
                threadId
            }
            val scopedKey = target.transportEnvironmentId?.let { coreClient.threadKey(it, rawOrRemoteThreadId) }
                ?: rawOrRemoteThreadId
            return when (val res = coreClient.stopThreadRun(scopedKey)) {
                si.goat.mobile.core.auth.CoreActionResult.Accepted -> BoardRescueResult.Ok
                is si.goat.mobile.core.auth.CoreActionResult.QueuedOffline -> BoardRescueResult.Ok
                is si.goat.mobile.core.auth.CoreActionResult.Unavailable -> BoardRescueResult.Failure(res.reason)
                is si.goat.mobile.core.auth.CoreActionResult.Rejected -> BoardRescueResult.Failure(res.message)
            }
        }

        override suspend fun forceStop(threadId: String, runId: String): BoardRescueResult =
            stop(threadId, runId)
    }

    /** Applies an inbound `HostFrame::BoardUpdate` frame and triggers resync if needed. */
    fun onBoardUpdateFrame(frame: JSONObject) {
        lastPushFrameAtMs = System.currentTimeMillis()
        val next = synchronized(lock) {
            val reduced = reduceBoardUpdateFrame(snapshot, frame, target.remoteNodeId) ?: return
            snapshot = reduced
            reduced
        }
        if (next.needsResync) {
            val scope = activeScopes.firstOrNull()
            scope?.launch { loadAndSubscribe(connectedViewModels.toList()) }
        } else {
            pushSnapshotToViewModels()
        }
    }

    /** Updates authoritative summary metadata (`readOnly`, `tombstoned`, `activeMemberCount`). */
    internal fun applySummaryMeta(meta: ParsedBoardSummaryMeta) {
        synchronized(lock) {
            snapshot = snapshot.copy(
                epoch = meta.epoch ?: snapshot.epoch,
                highWater = maxOf(snapshot.highWater, meta.highWater),
                activeCount = meta.activeMemberCount.coerceAtLeast(snapshot.memberships.count { it.active }),
                plan = snapshot.plan.copy(
                    readOnly = meta.readOnly,
                    tombstoned = meta.tombstoned,
                ),
            )
        }
        pushSnapshotToViewModels()
    }

    suspend fun loadSnapshotOnce(): Boolean {
        val rpc = liveRpc ?: return false
        val readAction = JSONObject()
            .put("action", "read")
            .put("input", JSONObject().put("boardId", boardId))
        val readRes = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(readAction), freshCid())
        if (readRes !is CoreValueResult.Success) {
            val errMsg = (readRes as? CoreValueResult.Failure)?.message ?: "Could not load board."
            connectedViewModels.forEach { it.applyError(message = errMsg, boardKnown = true) }
            return false
        }
        val readObj = extractActionResult(readRes.value)
        val eventsArr = readObj.optJSONArray("events")
        val events = buildList(eventsArr?.length() ?: 0) {
            if (eventsArr != null) {
                for (i in 0 until eventsArr.length()) {
                    eventsArr.optJSONObject(i)?.let(::parseBoardEventJson)?.let(::add)
                }
            }
        }.sortedBy { it.seq }
        val receipts = parseBoardResolvedReceipts(readObj)
        val epoch = if (readObj.isNull("epoch")) null else readObj.optString("epoch", "").trim().ifEmpty { null }
        val highWater = readObj.optLong("highWater", events.lastOrNull()?.seq ?: 0L)

        val membersAction = JSONObject()
            .put("action", "members")
            .put("input", JSONObject().put("boardId", boardId).put("includeInactive", true))
        val membersRes = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(membersAction), freshCid())
        val memberships = if (membersRes is CoreValueResult.Success) {
            val mObj = extractActionResult(membersRes.value)
            val arr = mObj.optJSONArray("memberships") ?: mObj.optJSONArray("members")
            buildList(arr?.length() ?: 0) {
                if (arr != null) {
                    for (i in 0 until arr.length()) arr.optJSONObject(i)?.let(::parseBoardMembershipJson)?.let(::add)
                }
            }
        } else {
            emptyList()
        }

        val planAction = JSONObject()
            .put("action", "plan_read")
            .put("input", JSONObject().put("boardId", boardId))
        val planRes = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(planAction), freshCid())
        val existingFlags = synchronized(lock) { Triple(snapshot.plan.readOnly, snapshot.plan.tombstoned, snapshot.activeCount) }
        val plan = if (planRes is CoreValueResult.Success) {
            val pObj = extractActionResult(planRes.value)
            parseBoardPlanJson(
                pObj.optJSONObject("plan") ?: pObj,
                readOnly = existingFlags.first,
                tombstoned = existingFlags.second,
            )
        } else {
            BoardPlanView(readOnly = existingFlags.first, tombstoned = existingFlags.second)
        }

        val channelsAction = JSONObject()
            .put("action", "channel")
            .put("input", JSONObject().put("boardId", boardId).put("op", "list"))
        val channelsRes = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(channelsAction), freshCid())
        val channels = if (channelsRes is CoreValueResult.Success) {
            val cObj = extractActionResult(channelsRes.value)
            parseBoardChannelsJson(cObj.optJSONArray("channels"))
        } else {
            emptyList()
        }

        synchronized(lock) {
            val liveActive = memberships.count { it.active }
            snapshot = LiveBoardSnapshotState(
                boardId = boardId,
                epoch = epoch ?: snapshot.epoch,
                highWater = maxOf(highWater, snapshot.highWater),
                events = events,
                receipts = receipts,
                memberships = memberships,
                channels = channels,
                plan = plan.copy(
                    readOnly = snapshot.plan.readOnly || plan.readOnly,
                    tombstoned = snapshot.plan.tombstoned || plan.tombstoned,
                ),
                activeCount = if (memberships.isNotEmpty()) liveActive else existingFlags.third,
                needsResync = false,
            )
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
        // SubscribeBoard is a closed command frame without clientRequestId.
        val res = rpc.performLiveViewRpc(target.transportEnvironmentId, "subscribe_board", params, null)
        if (res is CoreValueResult.Success) {
            val root = runCatching { JSONObject(res.value) }.getOrNull()
            val subObj = root?.optJSONObject("boardSubscription")
                ?: root?.optJSONObject("value")?.optJSONObject("boardSubscription")
                ?: root
            parseBoardSummaryMeta(subObj?.optJSONObject("summary"))?.let(::applySummaryMeta)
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
        if (ok) {
            runCatching { subscribeBoardOnHost() }
        }
    }

    private fun pushSnapshotToViewModels() {
        val snap = synchronized(lock) { snapshot }
        _summary.value = snap.summary()
        val titles = coreClient.workspace.value.threads.associate { t ->
            HostScopedThreadId.parse(t.id, t.environmentId).threadId to t.title
        }
        for (vm in connectedViewModels) {
            vm.applySnapshot(
                events = snap.events,
                receipts = snap.receipts,
                memberships = snap.memberships,
                activeCount = snap.activeCount,
                channels = snap.channels,
                threadTitles = titles,
                plan = snap.plan,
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
            // Keep the open board fresh via low-frequency reconciliation until the shared core frame
            // bus forwards `board_update` frames; once push frames arrive, reconciliation stays idle.
            while (isActive && connectedViewModels.isNotEmpty()) {
                delay(BOARD_FALLBACK_RECONCILE_INTERVAL_MS)
                if (System.currentTimeMillis() - lastPushFrameAtMs >= BOARD_FALLBACK_RECONCILE_INTERVAL_MS) {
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
                    if (connectedViewModels.isEmpty()) {
                        runCatching { unsubscribeBoardOnHost() }
                    }
                } finally {
                    cleanupScope.cancel()
                }
            }
            connScope.cancel()
        }
    }
}
