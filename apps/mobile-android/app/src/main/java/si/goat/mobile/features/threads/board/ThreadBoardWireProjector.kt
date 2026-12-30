package si.goat.mobile.features.threads.board

import org.json.JSONArray
import org.json.JSONObject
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

    data class Event(override val boardId: String, override val machineNodeId: String? = null, val event: BoardEvent) : ProjectedBoardUpdate
    data class Member(override val boardId: String, override val machineNodeId: String? = null, val membership: BoardMembership) : ProjectedBoardUpdate
    data class Receipt(override val boardId: String, override val machineNodeId: String? = null, val eventId: String, val state: BoardReceiptState) : ProjectedBoardUpdate
    data class Plan(override val boardId: String, override val machineNodeId: String? = null, val plan: BoardPlanView) : ProjectedBoardUpdate
    data class Channels(override val boardId: String, override val machineNodeId: String? = null, val channels: List<BoardChannel>) : ProjectedBoardUpdate
    data class Summary(
        override val boardId: String, override val machineNodeId: String? = null, val epoch: String?,
        val highWater: Long?, val activeMemberCount: Int?, val readOnly: Boolean?, val tombstoned: Boolean?,
    ) : ProjectedBoardUpdate
    data class Resync(override val boardId: String, override val machineNodeId: String? = null, val requiresFullReload: Boolean, val currentEpoch: String? = null) : ProjectedBoardUpdate
    data class Unknown(override val boardId: String, override val machineNodeId: String? = null, val rawType: String) : ProjectedBoardUpdate
}

/** Maps the boards Rust projects (`feed_projection/board.rs`). Without the Rust library there is no board to show. */
internal object MobileWireBoardProjector {
    fun projectBoardReadResult(rawJson: String): ProjectedBoardRead? {
        val root = MobileWireFfi.projectBoardReadResultJson(rawJson)?.let(::parseObject) ?: return null
        val boardId = root.nonBlank("boardId") ?: return null
        val events = deduplicateAndSortBoardEvents(root.optJSONArray("events").mapObjects(::mapEvent))
        val receipts = LinkedHashMap<String, BoardReceiptState>()
        root.optJSONArray("resolvedReceipts").mapObjects { receipt ->
            receipt.nonBlank("eventId")?.let { id ->
                receipts[id] = advanceBoardReceipt(receipts[id], mapReceiptState(receipt.nonBlank("state")) ?: BoardReceiptState.RESOLVED)
            }
        }
        return ProjectedBoardRead(
            boardId = boardId, epoch = root.nonBlank("epoch"),
            highWater = maxOf(root.optLong("highWater", 0L), events.lastOrNull()?.seq ?: 0L),
            events = events, receipts = receipts,
            members = deduplicateBoardMemberships(root.optJSONArray("members").mapObjects(::mapMembership)),
        )
    }

    fun projectBoardUpdate(
        rawJson: String,
        expectedMachineNodeId: String? = null,
        enforceMachineScope: Boolean = expectedMachineNodeId != null,
    ): ProjectedBoardUpdate? {
        val root = MobileWireFfi.projectBoardUpdateJson(rawJson)?.let(::parseObject) ?: return null
        val machine = root.optJSONObject("machine")?.nonBlank("nodeId")
        if (enforceMachineScope && machine != expectedMachineNodeId) return null
        val update = root.optJSONObject("update") ?: return null
        val boardId = root.nonBlank("boardId").orEmpty()
        return when (val kind = update.nonBlank("updateType")) {
            "event" -> update.optJSONObject("event")?.let(::mapEvent)?.let { ProjectedBoardUpdate.Event(boardId, machine, it) }
            "member" -> update.optJSONObject("membership")?.let(::mapMembership)?.let { ProjectedBoardUpdate.Member(boardId, machine, it) }
            "receipt" -> {
                val receipt = update.optJSONObject("receipt") ?: return null
                ProjectedBoardUpdate.Receipt(
                    boardId, machine, receipt.nonBlank("eventId") ?: return null, mapReceiptState(receipt.nonBlank("state")) ?: return null,
                )
            }
            "plan" -> update.optJSONObject("plan")?.let { ProjectedBoardUpdate.Plan(boardId, machine, mapPlan(it)) }
            "channels" -> ProjectedBoardUpdate.Channels(boardId, machine, update.optJSONArray("channels").mapObjects(::mapChannel))
            "summary" -> ProjectedBoardUpdate.Summary(
                boardId, machine, epoch = update.nonBlank("epoch"),
                highWater = update.present("high_water")?.optLong("high_water"),
                activeMemberCount = update.present("active_member_count")?.optInt("active_member_count"),
                readOnly = update.present("read_only")?.optBoolean("read_only"),
                tombstoned = update.present("tombstoned")?.optBoolean("tombstoned"),
            )
            "resync" -> ProjectedBoardUpdate.Resync(
                boardId, machine, update.optBoolean("requires_full_reload", true), update.nonBlank("current_epoch"),
            )
            else -> ProjectedBoardUpdate.Unknown(boardId, machine, update.nonBlank("raw_type") ?: kind.orEmpty())
        }
    }

    fun decodeSummaryMeta(obj: JSONObject?): BoardSummaryMeta? {
        val summary = projectPart("summary", "summary", obj) as? ProjectedBoardUpdate.Summary ?: return null
        if (summary.boardId.isEmpty()) return null
        return BoardSummaryMeta(
            boardId = summary.boardId, epoch = summary.epoch, highWater = summary.highWater ?: 0L,
            activeMemberCount = summary.activeMemberCount ?: 0, readOnly = summary.readOnly ?: false, tombstoned = summary.tombstoned ?: false,
        )
    }

    fun decodeEvent(obj: JSONObject): BoardEvent? = (projectPart("event", "event", obj) as? ProjectedBoardUpdate.Event)?.event

    fun decodeMemberships(arr: JSONArray?): List<BoardMembership> =
        arr.mapObjects { (projectPart("member", "membership", it) as? ProjectedBoardUpdate.Member)?.membership }

    fun decodePlan(planObj: JSONObject?, readOnly: Boolean = false, tombstoned: Boolean = false): BoardPlanView {
        val plan = (projectPart("plan", "plan", planObj) as? ProjectedBoardUpdate.Plan)?.plan ?: BoardPlanView()
        return plan.copy(readOnly = readOnly, tombstoned = tombstoned)
    }

    fun decodeChannels(arr: JSONArray?): List<BoardChannel> =
        (projectPart("channels", "channels", arr) as? ProjectedBoardUpdate.Channels)?.channels.orEmpty()

    /** One part of a board answer, projected as the update that carries the same part. */
    private fun projectPart(type: String, key: String, part: Any?): ProjectedBoardUpdate? =
        part?.let { projectBoardUpdate(JSONObject().put("type", type).put(key, it).toString()) }

    private fun mapEvent(obj: JSONObject): BoardEvent? {
        val eventId = obj.nonBlank("eventId") ?: return null
        return BoardEvent(
            seq = obj.optLong("seq", 0L), eventId = eventId, author = mapPrincipal(obj.optJSONObject("author")),
            kind = BoardEventKind.entries.firstOrNull { it.name.equals(obj.nonBlank("kind"), ignoreCase = true) } ?: BoardEventKind.OTHER,
            text = obj.optString("text", ""), urgent = obj.optBoolean("urgent", false),
            rootEventId = obj.nonBlank("rootEventId") ?: eventId, replyTo = obj.nonBlank("replyTo"), channel = obj.nonBlank("channel"),
            createdAtMs = obj.createdAtMs(), untrustedSource = obj.present("untrustedSource")?.optString("untrustedSource")?.trim(),
        )
    }

    private fun mapMembership(obj: JSONObject): BoardMembership? {
        val memberId = obj.nonBlank("memberId") ?: return null
        return BoardMembership(
            memberId = memberId, active = obj.optBoolean("active", false), threadKey = obj.nonBlank("threadKey") ?: memberId,
            origin = BoardMemberOrigin.entries.firstOrNull { it.name.equals(obj.nonBlank("origin"), ignoreCase = true) } ?: BoardMemberOrigin.EXPLICIT_JOIN,
            alias = obj.nonBlank("alias"), hostName = obj.nonBlank("hostName"), channels = stringList(obj.optJSONArray("channels")),
            status = BoardMemberStatus.entries.firstOrNull { it.name.equals(obj.nonBlank("status"), ignoreCase = true) },
            muted = obj.optBoolean("muted", false), lastReadSeq = obj.optLong("lastReadSeq", 0L),
        )
    }

    private fun mapPlan(plan: JSONObject): BoardPlanView {
        val title = plan.nonBlank("goalTitle")
        val line = plan.nonBlank("goalLine")
        val outcomes = plan.optJSONArray("outcomes").mapObjects { o -> o.nonBlank("id")?.let { it to o } }.mapIndexed { index, (id, o) ->
            BoardOutcome(id, o.nonBlank("text").orEmpty(), index, channel = o.nonBlank("channel"), members = stringList(o.optJSONArray("members")))
        }
        return BoardPlanView(
            goal = if (title != null || line != null) BoardGoal(title.orEmpty(), line.orEmpty()) else null,
            revision = plan.optLong("revision", 0L), outcomes = deduplicateBoardOutcomes(outcomes),
        )
    }

    private fun mapChannel(obj: JSONObject): BoardChannel? =
        if (obj.optBoolean("archived", false)) null else obj.nonBlank("name")?.let { BoardChannel(it, obj.createdAtMs()) }

    private fun mapPrincipal(author: JSONObject?): BoardAuthor = when (author?.nonBlank("kind")) {
        "person" -> BoardAuthor.Person
        "member" -> author.nonBlank("member_id")?.let(BoardAuthor::Member) ?: BoardAuthor.System
        else -> BoardAuthor.System
    }

    private fun mapReceiptState(raw: String?): BoardReceiptState? = BoardReceiptState.entries.firstOrNull { it.name.equals(raw, ignoreCase = true) }

    private fun parseObject(json: String): JSONObject? = runCatching { JSONObject(json) }.getOrNull()

    private fun <T : Any> JSONArray?.mapObjects(transform: (JSONObject) -> T?): List<T> =
        if (this == null) emptyList() else (0 until length()).mapNotNull { i -> optJSONObject(i)?.let(transform) }

    private fun stringList(arr: JSONArray?): List<String> =
        if (arr == null) emptyList() else (0 until arr.length()).mapNotNull { arr.optString(it, "").trim().ifEmpty { null } }

    private fun JSONObject.createdAtMs(): Long = LiveGoatCoreClientProjections.parseRfc3339Ms(nonBlank("createdAt")) ?: 0L

    private fun JSONObject.present(key: String): JSONObject? = takeIf { has(key) && !isNull(key) }

    private fun JSONObject.nonBlank(key: String): String? = present(key)?.optString(key, "")?.trim()?.ifEmpty { null }
}
