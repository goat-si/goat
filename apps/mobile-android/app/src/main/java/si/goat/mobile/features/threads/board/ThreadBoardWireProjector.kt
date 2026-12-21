package si.goat.mobile.features.threads.board

import java.util.Locale
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectFleetBoardUsageUniFfi
import si.goat.mobile.core.ffi.RustBoardApplyResult
import si.goat.mobile.core.ffi.RustBoardPatch
import si.goat.mobile.core.ffi.RustBoardProjectorHandle
import si.goat.mobile.core.ffi.RustBoardScope
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.MobileWireFfi

internal data class BoardSummaryMeta(
    val boardId: String,
    val epoch: String? = null,
    val highWater: Long = 0L,
    val activeMemberCount: Int = 0,
    val readOnly: Boolean = false,
    val tombstoned: Boolean = false,
)

internal data class ProjectedBoardRead(
    val boardId: String,
    val epoch: String?,
    val highWater: Long,
    val events: List<BoardEvent>,
    val receipts: Map<String, BoardReceiptState>,
    val members: List<BoardMembership>,
)

internal sealed interface ProjectedBoardUpdate {
    val boardId: String
    val machineNodeId: String?

    data class Event(
        override val boardId: String,
        override val machineNodeId: String? = null,
        val event: BoardEvent,
        val isResolved: Boolean = false,
    ) : ProjectedBoardUpdate
    data class Member(
        override val boardId: String,
        override val machineNodeId: String? = null,
        val membership: BoardMembership,
    ) : ProjectedBoardUpdate
    data class Receipt(
        override val boardId: String,
        override val machineNodeId: String? = null,
        val eventId: String,
        val state: BoardReceiptState,
    ) : ProjectedBoardUpdate
    data class Plan(
        override val boardId: String,
        override val machineNodeId: String? = null,
        val plan: BoardPlanView,
    ) : ProjectedBoardUpdate
    data class Channels(
        override val boardId: String,
        override val machineNodeId: String? = null,
        val channels: List<BoardChannel>,
    ) : ProjectedBoardUpdate
    data class Summary(
        override val boardId: String,
        override val machineNodeId: String? = null,
        val epoch: String?,
        val highWater: Long?,
        val activeMemberCount: Int?,
        val readOnly: Boolean?,
        val tombstoned: Boolean?,
    ) : ProjectedBoardUpdate
    data class Resync(
        override val boardId: String,
        override val machineNodeId: String? = null,
        val requiresFullReload: Boolean,
        val currentEpoch: String? = null,
    ) : ProjectedBoardUpdate
    data class Unknown(
        override val boardId: String,
        override val machineNodeId: String? = null,
        val rawType: String,
    ) : ProjectedBoardUpdate
}

/**
 * Rust `BoardProjectorHandle` (`board_ffi.rs`) + `mobile_wire_ffi` (`LANE-RS-9`) board projector
 * with a compact deterministic JVM fallback when native bindings are absent.
 *
 * Delegates canonical board snapshots and updates to [DirectFleetBoardUsageUniFfi.createBoardProjector]
 * (`BoardProjectorHandle`) first, preserves `readOnly`/`tombstoned`/`activeMemberCount`, and
 * enforces `machine.nodeId` scoping.
 */
internal object MobileWireBoardProjector {

    /** Creates a stateful Rust `BoardProjectorHandle` when native bindings (or test override) are linked. */
    fun createRustBoardProjector(): RustBoardProjectorHandle? =
        DirectFleetBoardUsageUniFfi.createBoardProjector()

    /** Resets a board scope in Rust `BoardProjectorHandle` and returns its typed [RustBoardPatch]. */
    fun resetRustBoardSnapshot(
        projector: RustBoardProjectorHandle,
        scope: RustBoardScope,
        snapshotJson: String,
    ): RustBoardPatch? = projector.resetSnapshotJson(scope, snapshotJson)

    /** Applies a board update frame in Rust `BoardProjectorHandle` with optional `machine.nodeId` enforcement. */
    fun applyRustBoardUpdate(
        projector: RustBoardProjectorHandle,
        scope: RustBoardScope,
        rawFrameJson: String,
        expectedMachineNodeId: String? = null,
        enforceMachineScope: Boolean = expectedMachineNodeId != null,
    ): RustBoardApplyResult? {
        val root = runCatching { JSONObject(rawFrameJson) }.getOrNull() ?: return null
        val frameMachineNodeId = root.optJSONObject("machine")?.nonBlank("nodeId", "node_id")
        if (enforceMachineScope && frameMachineNodeId != expectedMachineNodeId) return null
        val updateJson = root.optJSONObject("update")?.toString() ?: rawFrameJson
        return projector.applyUpdateJson(scope, updateJson)
    }

    fun projectBoardReadResult(rawJson: String): ProjectedBoardRead? {
        val rawOrig = runCatching { JSONObject(rawJson) }.getOrNull()
        projectReadViaRustBoardProjector(rawJson, rawOrig)?.let { return it }

        val projectedJson = MobileWireFfi.projectBoardReadResultJson(rawJson)
        val root = projectedJson?.let { runCatching { JSONObject(it) }.getOrNull() } ?: rawOrig ?: return null
        val boardId = root.nonBlank("boardId", "board_id") ?: rawOrig?.nonBlank("boardId", "board_id") ?: return null
        val epoch = root.nonBlank("epoch") ?: rawOrig?.nonBlank("epoch")

        val receipts = LinkedHashMap<String, BoardReceiptState>()
        ingestReceiptArray(root.optJSONArray("resolvedReceipts") ?: root.optJSONArray("resolved_receipts"), BoardReceiptState.RESOLVED, receipts)
        ingestReceiptArray(root.optJSONArray("receipts"), BoardReceiptState.READ, receipts)
        if (rawOrig != null && rawOrig !== root) {
            ingestReceiptArray(rawOrig.optJSONArray("resolvedReceipts"), BoardReceiptState.RESOLVED, receipts)
            ingestReceiptArray(rawOrig.optJSONArray("receipts"), BoardReceiptState.READ, receipts)
        }

        val eventsArr = root.optJSONArray("events") ?: rawOrig?.optJSONArray("events")
        val eventsById = LinkedHashMap<String, BoardEvent>(eventsArr?.length() ?: 0)
        if (eventsArr != null) {
            for (i in 0 until eventsArr.length()) {
                val obj = eventsArr.optJSONObject(i) ?: continue
                val ev = decodeEvent(obj) ?: continue
                eventsById[ev.eventId] = ev
                if (obj.optBoolean("isResolved", obj.optBoolean("is_resolved", obj.optBoolean("resolved", false)))) {
                    receipts[ev.eventId] = advanceBoardReceipt(receipts[ev.eventId], BoardReceiptState.RESOLVED)
                }
            }
        }
        val events = deduplicateAndSortBoardEvents(eventsById.values.toList())

        val membersArr = root.optJSONArray("members") ?: root.optJSONArray("memberships")
            ?: rawOrig?.optJSONArray("members") ?: rawOrig?.optJSONArray("memberships")
        val highWater = maxOf(
            root.optLong("highWater", root.optLong("high_water", 0L)),
            events.lastOrNull()?.seq ?: 0L,
        )
        return ProjectedBoardRead(boardId, epoch, highWater, events, receipts, deduplicateBoardMemberships(decodeMemberships(membersArr)))
    }

    private fun projectReadViaRustBoardProjector(rawJson: String, rawOrig: JSONObject?): ProjectedBoardRead? {
        val projector = createRustBoardProjector() ?: return null
        return projector.use { handle ->
            val readObj = rawOrig?.optJSONObject("read") ?: rawOrig
            val boardId = readObj?.nonBlank("boardId", "board_id")
                ?: rawOrig?.nonBlank("boardId", "board_id")
                ?: return null
            val epoch = readObj?.nonBlank("epoch") ?: rawOrig?.nonBlank("epoch").orEmpty()
            val scope = RustBoardScope(
                accountGeneration = 1L,
                environmentId = "local",
                machineId = "local",
                boardId = boardId,
                epoch = epoch,
            )
            val snapshotJson = if (rawOrig?.has("read") == true) {
                rawJson
            } else {
                JSONObject().put("read", rawOrig ?: return null).toString()
            }
            val patch = handle.resetSnapshotJson(scope, snapshotJson) ?: return null
            handle.removeScope(scope)
            ProjectedBoardRead(
                boardId = patch.boardId.ifBlank { boardId },
                epoch = patch.epoch.takeIf { it.isNotBlank() } ?: epoch.takeIf { it.isNotBlank() },
                highWater = maxOf(patch.highWaterSeq, patch.events.lastOrNull()?.seq ?: 0L),
                events = patch.events,
                receipts = patch.receipts,
                members = patch.members,
            )
        }
    }

    fun projectBoardUpdate(
        rawJson: String,
        expectedMachineNodeId: String? = null,
        enforceMachineScope: Boolean = expectedMachineNodeId != null,
    ): ProjectedBoardUpdate? {
        val rawOrig = runCatching { JSONObject(rawJson) }.getOrNull()
        val projectedJson = MobileWireFfi.projectBoardUpdateJson(rawJson)
        val root = projectedJson?.let { runCatching { JSONObject(it) }.getOrNull() } ?: rawOrig ?: return null

        val frameMachineNodeId = root.optJSONObject("machine")?.nonBlank("nodeId", "node_id")
            ?: rawOrig?.optJSONObject("machine")?.nonBlank("nodeId", "node_id")
        if (enforceMachineScope && frameMachineNodeId != expectedMachineNodeId) return null

        val update = root.optJSONObject("update") ?: root
        val rawUpdate = rawOrig?.optJSONObject("update") ?: rawOrig
        val kind = (update.nonBlank("updateType", "type") ?: "").lowercase(Locale.US)
        val boardId = root.nonBlank("boardId", "board_id")
            ?: update.nonBlank("board_id", "boardId")
            ?: update.optJSONObject("event")?.nonBlank("boardId", "board_id")
            ?: update.optJSONObject("plan")?.nonBlank("boardId", "board_id")
            ?: update.optJSONObject("summary")?.nonBlank("boardId", "board_id")
            ?: rawOrig?.nonBlank("boardId", "board_id")
            ?: ""

        return when (kind) {
            "event" -> {
                val evObj = update.optJSONObject("event") ?: rawUpdate?.optJSONObject("event") ?: return null
                val ev = decodeEvent(evObj) ?: return null
                ProjectedBoardUpdate.Event(
                    boardId, frameMachineNodeId, ev,
                    isResolved = evObj.optBoolean("isResolved", evObj.optBoolean("is_resolved", false)),
                )
            }
            "member" -> {
                val memberObj = update.optJSONObject("membership") ?: update.optJSONObject("member")
                    ?: rawUpdate?.optJSONObject("membership") ?: rawUpdate?.optJSONObject("member")
                    ?: update.takeIf { it.has("member_id") || it.has("memberId") } ?: return null
                ProjectedBoardUpdate.Member(boardId, frameMachineNodeId, decodeMembership(memberObj) ?: return null)
            }
            "receipt" -> {
                val receiptObj = update.optJSONObject("receipt") ?: rawUpdate?.optJSONObject("receipt")
                    ?: update.takeIf { it.has("event_id") || it.has("eventId") } ?: return null
                val eventId = receiptObj.nonBlank("eventId", "event_id") ?: return null
                val state = parseReceiptState(receiptObj.nonBlank("state")) ?: return null
                ProjectedBoardUpdate.Receipt(boardId, frameMachineNodeId, eventId, state)
            }
            "plan" -> {
                val planObj = update.optJSONObject("plan") ?: rawUpdate?.optJSONObject("plan")
                    ?: update.takeIf { it.has("revision") || it.has("outcomes") } ?: return null
                ProjectedBoardUpdate.Plan(boardId, frameMachineNodeId, decodePlan(planObj))
            }
            "channels" -> {
                val updateArr = update.optJSONArray("channels")
                val rawArr = rawUpdate?.optJSONArray("channels")
                val preferRaw = rawArr != null && rawArr.length() > 0 && rawArr.optJSONObject(0) != null &&
                    (updateArr == null || updateArr.length() == 0 || updateArr.optJSONObject(0) == null)
                ProjectedBoardUpdate.Channels(boardId, frameMachineNodeId, decodeChannels(if (preferRaw) rawArr else (updateArr ?: rawArr)))
            }
            "summary" -> {
                val rawSummary = update.optJSONObject("summary") ?: rawUpdate?.optJSONObject("summary")
                val highWater = when {
                    update.has("high_water") && !update.isNull("high_water") -> update.optLong("high_water")
                    update.has("highWater") && !update.isNull("highWater") -> update.optLong("highWater")
                    rawSummary != null && rawSummary.has("highWater") && !rawSummary.isNull("highWater") -> rawSummary.optLong("highWater")
                    else -> null
                }
                ProjectedBoardUpdate.Summary(
                    boardId = boardId,
                    machineNodeId = frameMachineNodeId,
                    epoch = update.nonBlank("epoch") ?: rawSummary?.nonBlank("epoch"),
                    highWater = highWater,
                    activeMemberCount = rawSummary?.takeIf { it.has("activeMemberCount") && !it.isNull("activeMemberCount") }?.optInt("activeMemberCount"),
                    readOnly = rawSummary?.takeIf { it.has("readOnly") && !it.isNull("readOnly") }?.optBoolean("readOnly"),
                    tombstoned = rawSummary?.takeIf { it.has("tombstoned") && !it.isNull("tombstoned") }?.optBoolean("tombstoned"),
                )
            }
            "resync" -> {
                val requiresReload = when {
                    update.has("requires_full_reload") && !update.isNull("requires_full_reload") -> update.optBoolean("requires_full_reload", true)
                    update.has("requiresFullReload") && !update.isNull("requiresFullReload") -> update.optBoolean("requiresFullReload", true)
                    else -> true
                }
                val currentEpoch = update.nonBlank("current_epoch", "currentEpoch")
                    ?: update.optJSONObject("error")?.nonBlank("currentEpoch", "current_epoch")
                    ?: rawUpdate?.optJSONObject("error")?.nonBlank("currentEpoch", "current_epoch")
                ProjectedBoardUpdate.Resync(boardId, frameMachineNodeId, requiresReload, currentEpoch)
            }
            else -> ProjectedBoardUpdate.Unknown(boardId, frameMachineNodeId, kind)
        }
    }

    fun decodeSummaryMeta(obj: JSONObject?): BoardSummaryMeta? {
        if (obj == null) return null
        val boardId = obj.nonBlank("boardId", "board_id") ?: return null
        return BoardSummaryMeta(
            boardId = boardId,
            epoch = obj.nonBlank("epoch"),
            highWater = obj.optLong("highWater", obj.optLong("high_water", 0L)).coerceAtLeast(0L),
            activeMemberCount = obj.optInt("activeMemberCount", obj.optInt("active_member_count", 0)).coerceAtLeast(0),
            readOnly = obj.optBoolean("readOnly", obj.optBoolean("read_only", false)),
            tombstoned = obj.optBoolean("tombstoned", false),
        )
    }

    fun decodeEvent(obj: JSONObject): BoardEvent? {
        val eventId = obj.nonBlank("eventId", "event_id", "id") ?: return null
        val seq = obj.optLong("seq", -1L)
        if (seq < 0L) return null
        return BoardEvent(
            seq = seq,
            eventId = eventId,
            author = decodePrincipal(obj.optJSONObject("author")),
            kind = parseEventKind(obj.nonBlank("kind")),
            text = obj.optString("text", ""),
            urgent = obj.optBoolean("urgent", false),
            rootEventId = obj.nonBlank("rootEventId", "root_event_id") ?: eventId,
            replyTo = obj.nonBlank("replyTo", "reply_to"),
            channel = obj.nonBlank("channel"),
            createdAtMs = parseTimestampMs(obj, "createdAtMs", "created_at_ms", "createdAt", "created_at"),
        )
    }

    fun decodeMemberships(arr: JSONArray?): List<BoardMembership> =
        if (arr == null) emptyList() else buildList(arr.length()) {
            for (i in 0 until arr.length()) arr.optJSONObject(i)?.let(::decodeMembership)?.let(::add)
        }

    fun decodeMembership(obj: JSONObject): BoardMembership? {
        val memberId = obj.nonBlank("memberId", "member_id") ?: return null
        val origin = when (obj.nonBlank("origin")?.lowercase(Locale.US)) {
            "owner" -> BoardMemberOrigin.OWNER
            "implicit_child" -> BoardMemberOrigin.IMPLICIT_CHILD
            else -> BoardMemberOrigin.EXPLICIT_JOIN
        }
        val status = when (obj.nonBlank("status")?.lowercase(Locale.US)) {
            "working" -> BoardMemberStatus.WORKING
            "waiting" -> BoardMemberStatus.WAITING
            "done" -> BoardMemberStatus.DONE
            "muted" -> BoardMemberStatus.MUTED
            else -> null
        }
        return BoardMembership(
            memberId = memberId,
            active = obj.optBoolean("active", true),
            threadKey = obj.nonBlank("threadKey", "thread_key") ?: memberId,
            origin = origin,
            alias = obj.nonBlank("alias"),
            hostName = obj.nonBlank("hostName", "host_name"),
            channels = stringList(obj.optJSONArray("channels")),
            status = status,
            muted = obj.optBoolean("muted", false),
            lastReadSeq = obj.optLong("lastReadSeq", obj.optLong("last_read_seq", 0L)),
        )
    }

    fun decodePlan(planObj: JSONObject?, readOnly: Boolean = false, tombstoned: Boolean = false): BoardPlanView {
        if (planObj == null) return BoardPlanView(readOnly = readOnly, tombstoned = tombstoned)
        val goalObj = planObj.optJSONObject("goal")
        val goalTitle = goalObj?.nonBlank("title") ?: planObj.nonBlank("goalTitle", "goal_title")
        val goalLine = goalObj?.nonBlank("line") ?: planObj.nonBlank("goalLine", "goal_line")
        val goal = if (goalTitle != null || goalLine != null) BoardGoal(goalTitle.orEmpty(), goalLine.orEmpty()) else null
        val outcomesArr = planObj.optJSONArray("outcomes")
        val outcomes = buildList(outcomesArr?.length() ?: 0) {
            if (outcomesArr != null) {
                for (i in 0 until outcomesArr.length()) {
                    val o = outcomesArr.optJSONObject(i) ?: continue
                    val id = o.nonBlank("id").orEmpty()
                    val text = o.nonBlank("text").orEmpty()
                    if (id.isEmpty() && text.isEmpty()) continue
                    val status = when (o.nonBlank("status")?.lowercase(Locale.US)) {
                        "needs_you" -> BoardOutcomeStatus.NEEDS_YOU
                        "working" -> BoardOutcomeStatus.WORKING
                        "done" -> BoardOutcomeStatus.DONE
                        "waiting" -> BoardOutcomeStatus.WAITING
                        else -> null
                    }
                    val latestSeq = when {
                        o.has("latestSeq") && !o.isNull("latestSeq") -> o.optLong("latestSeq")
                        o.has("latest_seq") && !o.isNull("latest_seq") -> o.optLong("latest_seq")
                        else -> null
                    }
                    add(
                        BoardOutcome(
                            id = id.ifEmpty { "outcome-$i" }, text = text, index = i, status = status,
                            latestSeq = latestSeq, channel = o.nonBlank("channel"),
                            members = stringList(o.optJSONArray("members")),
                            hostNames = stringList(o.optJSONArray("hostNames") ?: o.optJSONArray("host_names")),
                        ),
                    )
                }
            }
        }
        return BoardPlanView(
            goal = goal,
            revision = planObj.optLong("revision", 0L),
            readOnly = planObj.optBoolean("readOnly", planObj.optBoolean("read_only", readOnly)),
            tombstoned = planObj.optBoolean("tombstoned", tombstoned),
            outcomes = outcomes,
        )
    }

    fun decodeChannels(arr: JSONArray?): List<BoardChannel> =
        if (arr == null) emptyList() else buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val c = arr.optJSONObject(i)
                if (c != null) {
                    if (c.optBoolean("archived", false)) continue
                    val name = c.nonBlank("name") ?: continue
                    add(BoardChannel(name, parseTimestampMs(c, "createdAtMs", "created_at_ms", "createdAt", "created_at")))
                } else if (!arr.isNull(i)) {
                    arr.optString(i, "").trim().takeIf { it.isNotEmpty() }?.let { add(BoardChannel(it, 0L)) }
                }
            }
        }

    private fun decodePrincipal(authorObj: JSONObject?): BoardAuthor = when (authorObj?.nonBlank("kind")?.lowercase(Locale.US)) {
        "person" -> BoardAuthor.Person
        "member" -> authorObj.nonBlank("member_id", "memberId")?.let { BoardAuthor.Member(it) } ?: BoardAuthor.System
        else -> BoardAuthor.System
    }

    private fun parseEventKind(raw: String?): BoardEventKind = when (raw?.trim()?.lowercase(Locale.US)) {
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

    private fun parseReceiptState(raw: String?): BoardReceiptState? = when (raw?.trim()?.lowercase(Locale.US)) {
        "posted" -> BoardReceiptState.POSTED
        "queued" -> BoardReceiptState.QUEUED
        "accepted" -> BoardReceiptState.ACCEPTED
        "read" -> BoardReceiptState.READ
        "resolved" -> BoardReceiptState.RESOLVED
        else -> null
    }

    private fun ingestReceiptArray(
        arr: JSONArray?,
        defaultState: BoardReceiptState,
        target: MutableMap<String, BoardReceiptState>,
    ) {
        if (arr == null) return
        for (i in 0 until arr.length()) {
            val obj = arr.optJSONObject(i)
            if (obj != null) {
                val eventId = obj.nonBlank("eventId", "event_id") ?: continue
                target[eventId] = advanceBoardReceipt(target[eventId], parseReceiptState(obj.nonBlank("state")) ?: defaultState)
            } else {
                arr.optString(i, "").trim().takeIf { it.isNotEmpty() }?.let {
                    target[it] = advanceBoardReceipt(target[it], defaultState)
                }
            }
        }
    }

    private fun stringList(arr: JSONArray?): List<String> =
        if (arr == null) emptyList() else buildList(arr.length()) {
            for (i in 0 until arr.length()) arr.optString(i, "").trim().takeIf { it.isNotEmpty() }?.let(::add)
        }

    private fun parseTimestampMs(
        obj: JSONObject,
        msKeyCamel: String,
        msKeySnake: String,
        isoKeyCamel: String,
        isoKeySnake: String,
    ): Long {
        if (obj.has(msKeyCamel) && !obj.isNull(msKeyCamel)) obj.optLong(msKeyCamel, 0L).takeIf { it > 0L }?.let { return it }
        if (obj.has(msKeySnake) && !obj.isNull(msKeySnake)) obj.optLong(msKeySnake, 0L).takeIf { it > 0L }?.let { return it }
        return LiveGoatCoreClientProjections.parseRfc3339Ms(obj.nonBlank(isoKeyCamel, isoKeySnake)) ?: 0L
    }

    private fun JSONObject.nonBlank(vararg keys: String): String? {
        for (k in keys) if (has(k) && !isNull(k)) optString(k, "").trim().takeIf { it.isNotEmpty() }?.let { return it }
        return null
    }
}
