package si.goat.mobile.core.ffi

import org.json.JSONArray
import org.json.JSONObject

/** Stands in for thread_reads_ffi.rs on a JVM without the Rust library. An app never contains it. ThreadReadsVectorsTest holds it to the vectors. */
internal object DirectThreadReadsUniFfi : ThreadReadsFfi {
    override fun readQueue(saved: String?): RustReadQueue = ReadQueueStandIn(saved)
    override fun showUnread(threads: List<RustThreadNews>): List<Boolean> =
        threads.map { it.cardUnread && (it.readHere == null || it.appliedSeq > it.readHere) }

    override fun placePriorityRows(rows: List<RustPriorityRow>): List<RustPriorityPlace> = rows.withIndex()
        .mapNotNull { (index, row) -> rank(row)?.let { RustPriorityPlace(index, it) } }
        .sortedWith(compareBy<RustPriorityPlace> { it.rank }.thenByDescending { rows[it.row].promptedAtMs }.thenBy { rows[it.row].key })

    private fun rank(row: RustPriorityRow): Int? {
        val own = when {
            row.needsPerson -> 0
            row.isRemoteTask -> null
            row.isRunning -> 1
            row.isUnread -> 2
            else -> null
        }
        val lifted = when (row.launchLift) {
            null -> null
            RustPriorityLift.APPROVAL, RustPriorityLift.INPUT -> 0
            RustPriorityLift.WORKING -> 1
            RustPriorityLift.UNSEEN -> 2
        }
        return listOfNotNull(own, lifted).minOrNull() ?: 2.takeIf { row.heldSettled == row.isSettled }
    }
}

/** domains/thread_reads/queue.rs. */
private class ReadQueueStandIn(saved: String?) : RustReadQueue {
    private class Waiting(var mark: RustReadMark, var token: Long? = null, var sentSeq: Long = 0L)
    private class Host(val connection: String, val takesBatches: Boolean, val forwardsReads: Boolean)

    private val waiting = java.util.TreeMap<String, Waiting>()
    private val hosts = HashMap<String, Host>()
    private val away = HashMap<RustReadRoute, Long>()
    private val unbatched = HashSet<RustReadRoute>()
    private var lastToken = 0L

    init {
        val marks = saved?.let {
            runCatching {
                val reads = JSONObject(it).getJSONArray("reads")
                (0 until reads.length()).map(reads::getJSONObject).map { read ->
                    val route = RustReadRoute(read.getString("host_id"), read.standInText("node_id"))
                    RustReadMark(read.getString("key"), route, read.standInText("machine_name"), read.getString("thread_id"), read.getLong("seq"))
                }
            }.getOrNull()
        }
        if (marks != null) note(marks)
    }

    @Synchronized
    override fun save(): String = JSONObject().put("version", 1).put(
        "reads",
        JSONArray(waiting.values.map { (it.mark) }.map {
            JSONObject().put("key", it.key).put("host_id", it.route.hostId).putOpt("node_id", it.route.nodeId)
                .putOpt("machine_name", it.machineName).put("thread_id", it.threadId).put("seq", it.seq)
        }),
    ).toString()

    @Synchronized
    override fun note(marks: List<RustReadMark>): List<String> = marks.mapNotNull { mark ->
        val held = waiting[mark.key]
        when {
            held != null -> {
                if (held.mark.route != mark.route) held.token = null
                held.mark = mark.copy(seq = maxOf(held.mark.seq, mark.seq))
                null
            }
            mark.seq <= 0L || waiting.size >= MAX_WAITING -> mark.key
            else -> { waiting[mark.key] = Waiting(mark); null }
        }
    }

    @Synchronized override fun forget(keys: List<String>) { keys.forEach(waiting::remove) }

    @Synchronized
    override fun forgetHost(hostId: String) {
        hostGone(hostId)
        waiting.values.removeAll { it.mark.route.hostId == hostId }
        startOver(hostId)
    }

    @Synchronized
    override fun hostReady(hostId: String, connection: String, takesBatches: Boolean, forwardsReads: Boolean) {
        if (hosts[hostId]?.connection != connection) { hostGone(hostId); startOver(hostId) }
        hosts[hostId] = Host(connection, takesBatches, forwardsReads)
    }

    private fun startOver(hostId: String) {
        away.keys.removeAll { it.hostId == hostId }
        unbatched.removeAll { it.hostId == hostId }
    }

    @Synchronized
    override fun hostGone(hostId: String) {
        hosts.remove(hostId)
        waiting.values.filter { it.mark.route.hostId == hostId }.forEach { it.token = null }
    }

    @Synchronized override fun machineBack(route: RustReadRoute): Boolean = away.remove(route) != null
    @Synchronized override fun machineHeard(route: RustReadRoute, nowMs: Long): Boolean =
        away[route]?.let { nowMs - it >= RETRY_AFTER_MS } == true && machineBack(route)

    @Synchronized
    override fun nextCommands(): List<RustReadCommand> = waiting.values.groupBy { it.mark.route }.flatMap { (route, all) ->
        val host = hosts[route.hostId]
        if (host == null || route in away || route.nodeId != null && !host.forwardsReads) return@flatMap emptyList()
        val busy = all.mapNotNullTo(HashSet()) { it.token }.size
        val ready = all.filter { it.token == null }
        val takesBatches = host.takesBatches && route !in unbatched
        when {
            takesBatches && busy > 0 || ready.isEmpty() -> emptyList()
            takesBatches && ready.size > 1 -> listOf(command(route, ready.take(PER_COMMAND), true))
            else -> ready.take((AT_ONCE - busy).coerceAtLeast(0)).map { command(route, listOf(it), false) }
        }
    }

    private fun command(route: RustReadRoute, some: List<Waiting>, isBatch: Boolean): RustReadCommand {
        val token = ++lastToken
        some.forEach { it.token = token; it.sentSeq = it.mark.seq }
        val entries = some.map { JSONObject().put("threadId", it.mark.threadId).put("seq", it.mark.seq) }
        val params = if (isBatch) JSONObject().put("entries", JSONArray(entries)) else entries.single()
        route.nodeId?.let { params.put("machine", JSONObject().put("nodeId", it).put("name", some.first().mark.machineName ?: it)) }
        return RustReadCommand(token, route.hostId, if (isBatch) "mark_read_many" else "mark_read", isBatch, params.toString())
    }

    @Synchronized
    override fun finish(token: Long, isBatch: Boolean, answerJson: String?, errorCode: String?, nowMs: Long): RustReadOutcome {
        val mine = waiting.values.filter { it.token == token }
        mine.forEach { it.token = null }
        val sent = mine.map { it.mark.copy(seq = it.sentSeq) }
        if (answerJson == null && (errorCode == null || errorCode in PASSING)) {
            sent.forEach { away[it.route] = nowMs }
            return RustReadOutcome(emptyList(), emptyList())
        }
        if (answerJson == null && isBatch && errorCode in BATCH_REFUSALS) {
            sent.forEach { unbatched += it.route }
            return RustReadOutcome(emptyList(), emptyList())
        }
        mine.filter { it.mark.seq <= it.sentSeq }.forEach { waiting.remove(it.mark.key) }
        if (answerJson == null) return RustReadOutcome(emptyList(), sent)
        if (!isBatch) return RustReadOutcome(sent, emptyList())
        val failed = runCatching { JSONObject(answerJson).getJSONObject("markReadMany").getJSONArray("failed") }.getOrNull()
            ?: return RustReadOutcome(emptyList(), sent)
        val missing = (0 until failed.length()).mapTo(HashSet()) { failed.getJSONObject(it).optString("threadId") }
        val (refused, read) = sent.partition { it.threadId in missing }
        return RustReadOutcome(read, refused)
    }

    @Synchronized override fun routes() = waiting.values.mapTo(HashSet()) { it.mark.route }
    @Synchronized override fun waiting() = waiting.mapValues { it.value.mark.seq }

    private companion object {
        const val PER_COMMAND = 500
        const val MAX_WAITING = 5_000
        const val AT_ONCE = 4
        const val RETRY_AFTER_MS = 30_000L
        val PASSING = setOf("unavailable", "peer_unreachable", "internal", "unknown_outcome", "outcome_unknown", "resource_exhausted", "deadline_exceeded", "timeout")
        val BATCH_REFUSALS = setOf("failed_precondition", "remote_outdated", "invalid_request", "bad_frame", "remote_unsupported")
    }
}
