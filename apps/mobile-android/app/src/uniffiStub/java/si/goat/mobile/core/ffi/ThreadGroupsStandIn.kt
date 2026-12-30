package si.goat.mobile.core.ffi

import org.json.JSONArray
import org.json.JSONObject

internal fun JSONArray.standInObjects(): List<JSONObject> = List(length(), ::getJSONObject)
internal fun JSONObject.standInText(key: String): String? = if (isNull(key)) null else getString(key)

/** domains/thread_groups/rollups.rs. */
internal class ThreadGroupsStandIn : RustThreadGroups {
    private class Row(
        val key: String, val kind: String, val owner: String?, val ownerNode: String?, val counts: RustGroupCounts, val latestSeq: Long,
        val projectId: String?, val botId: String?, val latestActivityMs: Long?, val isOwnerMissing: Boolean,
    ) {
        val isThread get() = kind == "thread"
        val mainKind get() = when (kind) {
            "project" -> RustMainGroupKind.PROJECT
            "other" -> RustMainGroupKind.OTHER
            "bot" -> RustMainGroupKind.BOT
            else -> RustMainGroupKind.OWNER_MISSING.takeIf { isThread && isOwnerMissing }
        }
    }

    private class Machine(
        val epoch: String, var seq: Long, var isStale: Boolean, val namedTopLevel: Boolean, val rows: java.util.TreeMap<String, Row> = java.util.TreeMap(),
    ) {
        var groupCount = 0L
        var omitted = 0L
        val hasEveryGroup get() = omitted == 0L && rows.size.toLong() == groupCount
    }

    private val machines = HashMap<String?, Machine>()

    @Synchronized
    override fun applyFrameJson(frameJson: String): Boolean = runCatching {
        val frame = JSONObject(frameJson)
        val node = frame.standInText("nodeId")
        val epoch = frame.getString("epoch")
        val seq = frame.getLong("seq")
        val rows = frame.getJSONArray("rows").standInObjects().map { row ->
            Row(
                row.getString("groupKey"), row.getString("kind"), row.standInText("ownerThreadId"), row.standInText("ownerNodeId"),
                RustGroupCounts(row.getLong("total"), row.getLong("running"), row.getLong("needsYou"), row.getLong("unread")), row.getLong("latestSeq"),
                row.standInText("projectId"), row.standInText("botId"),
                row.standInText("latestActivityAt")?.let { runCatching { java.time.OffsetDateTime.parse(it).toInstant().toEpochMilli() }.getOrNull() },
                row.optBoolean("ownerMissing"),
            )
        }
        if (frame.optBoolean("reset")) machines.remove(node)
        else if (machines[node].let { it == null || it.epoch != epoch || it.seq > seq }) return false
        val held = machines.getOrPut(node) {
            // The top-level groups come before the other groups under threads, so one of those shows that no top-level group was cut off.
            Machine(epoch, seq, false, frame.optBoolean("reset") && rows.dropWhile { it.isThread }.any { it.isThread })
        }
        held.seq = seq
        held.isStale = frame.optBoolean("stale")
        held.groupCount = frame.optLong("groupCount", rows.size.toLong())
        held.omitted = frame.optLong("omittedCount")
        for (row in rows) if (row.counts.total == 0L) held.rows.remove(row.key) else held.rows[row.key] = row
        true
    }.getOrDefault(false)

    @Synchronized override fun clearMachine(nodeId: String?) { machines.remove(nodeId) }
    @Synchronized override fun clear() = machines.clear()
    @Synchronized override fun isKnown(nodeId: String?): Boolean = nodeId in machines

    @Synchronized
    override fun threadGroups(nodeId: String?): List<RustThreadGroup> {
        val machine = machines[nodeId] ?: return emptyList()
        return machine.rows.values.filter { it.isThread && it.owner != null }
            .map { RustThreadGroup(nodeId, it.key, it.owner!!, it.ownerNode, it.counts, machine.epoch, it.latestSeq, machine.isStale) }
    }

    @Synchronized
    override fun mainGroups(): List<RustMainGroups> = machines.entries.sortedWith(compareBy { it.key }).map { (nodeId, machine) ->
        val hasAllTopLevel = machine.hasEveryGroup ||
            machine.omitted == 0L && machine.namedTopLevel && (nodeId == null || machine.groupCount <= LINKED_MACHINE_GROUPS_MAX)
        RustMainGroups(
            nodeId, machine.isStale, machine.hasEveryGroup, hasAllTopLevel,
            machine.rows.values.mapNotNull { row -> row.mainKind?.let { RustMainGroup(row.key, it, row.projectId, row.botId, row.counts, row.latestActivityMs, row.latestSeq) } },
            machine.epoch,
        )
    }

    private companion object { const val LINKED_MACHINE_GROUPS_MAX = 5_000L }
}

/** domains/thread_groups/sheet.rs. */
internal class GroupSheetStandIn : RustGroupSheet {
    private val cards = HashMap<RustSheetThreadKey, RustSheetThread>()
    private val removedInFlight = HashSet<RustSheetThreadKey>()
    private var cursor: String? = null
    private var atEnd = false
    private var remaining = 0
    private var nextToken = 0L
    private var inFlight: Long? = null
    private var failed = false
    private var closed = false

    private val RustSheetThread.key get() = RustSheetThreadKey(machineId, threadId)
    private val RustSheetThread.rank get() = if (needsYou) 0 else if (running) 1 else if (unread) 2 else 3

    @Synchronized
    override fun view(filter: RustGroupFilter): RustGroupSheetView {
        val shown = cards.values.filter {
            when (filter) {
                RustGroupFilter.RUNNING -> it.rank <= 1
                RustGroupFilter.UNREAD -> it.unread
                RustGroupFilter.ALL -> true
            }
        }.sortedWith(compareBy<RustSheetThread> { it.rank }.thenByDescending { it.updatedAtMs }.thenBy { it.machineId }.thenBy { it.threadId })
        return RustGroupSheetView(shown.map { it.key }, cards.size, remaining, hasMore = !closed && !atEnd, isLoading = inFlight != null, loadFailed = failed)
    }

    @Synchronized
    override fun beginLoad(): RustSheetLoad? {
        if (closed || atEnd || inFlight != null) return null
        failed = false
        return RustSheetLoad(++nextToken, cursor).also { inFlight = it.token }
    }

    @Synchronized
    override fun finishLoad(token: Long, threads: List<RustSheetThread>, nextCursor: String?, remaining: Int): Boolean {
        if (inFlight != token) return false
        inFlight = null
        threads.filter { it.key !in removedInFlight }.forEach(::put)
        removedInFlight.clear()
        atEnd = nextCursor == null
        cursor = nextCursor
        this.remaining = remaining
        return true
    }

    @Synchronized
    override fun failLoad(token: Long): Boolean {
        if (inFlight != token) return false
        inFlight = null
        removedInFlight.clear()
        failed = true
        return true
    }

    @Synchronized
    override fun upsert(threads: List<RustSheetThread>) {
        if (closed) return
        threads.forEach { removedInFlight.remove(it.key); put(it) }
    }

    @Synchronized
    override fun remove(key: RustSheetThreadKey) {
        if (inFlight != null) removedInFlight.add(key)
        cards.remove(key)
    }

    @Synchronized
    override fun close() {
        cards.clear()
        removedInFlight.clear()
        cursor = null
        remaining = 0
        inFlight = null
        failed = false
        closed = true
    }

    private fun put(thread: RustSheetThread) {
        if ((cards[thread.key]?.cardSeq ?: 0L) > thread.cardSeq) return
        if (thread.archived) cards.remove(thread.key) else cards[thread.key] = thread
    }
}
