package si.goat.mobile.core.rpc

import java.util.TreeMap
import org.json.JSONArray
import org.json.JSONObject

/**
 * Which messages of a bot are the end of a turn it already answered ("Sent."), as on the web (`createBotResultWatermarks` in
 * packages/goat2-client/src/botNotifyDedup.ts) and iOS (`GoatBotPageProjection`). A run owes one result for each message of a
 * person it carries, the oldest first. Once all have one, what the bot still writes in that run is not for the person.
 *
 * Pages come twice, late and with holes between them. So the lines are kept by their number and read again in order, and
 * nothing is hidden in a run whose start is not in the same unbroken stretch.
 */
internal object BotAnsweredRuns {
    private const val MAX_THREADS = 64
    private const val MAX_LINES = 1_500

    private class Log {
        val lines = TreeMap<Long, JSONObject>()
        /** Unbroken stretches of the log, first number to last. */
        val stretches = TreeMap<Long, Long>()
        var facts: Facts? = null
    }

    private class Facts(val hidden: Set<String>, val told: Set<String>, val isLiveAnswered: Boolean)

    private val threads = object : LinkedHashMap<String, Log>(16, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Log>?) = size > MAX_THREADS
    }

    /** [lines] are a stretch of the log without holes. */
    fun record(rawThreadId: String, lines: List<JSONObject>) {
        val seqs = lines.map { it.optLong("seq", 0L) }.filter { it > 0L }
        if (seqs.isEmpty()) return
        synchronized(this) {
            val log = threads.getOrPut(rawThreadId) { Log() }
            log.join(seqs.min(), seqs.max())
            for (line in lines) {
                val seq = line.optLong("seq", 0L)
                if (seq > 0L) kept(line)?.let { log.lines[seq] = it }
            }
            while (log.lines.size > MAX_LINES) {
                val dropped = log.lines.pollFirstEntry()?.key ?: break
                log.startAfter(dropped)
            }
            log.facts = null
        }
    }

    fun forget(rawThreadId: String) { synchronized(this) { threads.remove(rawThreadId) } }

    /** Whether the message [itemId] came after its run had answered everything. */
    fun hides(rawThreadId: String, runId: String?, itemId: String): Boolean =
        runId != null && facts(rawThreadId)?.hidden?.contains(key(runId, itemId)) == true

    /** Whether the host also sent [text] to the person in this run. The feed keeps one row for both. */
    fun wasTold(rawThreadId: String, runId: String?, text: String): Boolean =
        runId != null && facts(rawThreadId)?.told?.contains(key(runId, text.trim())) == true

    /** Whether the run that goes on now has answered everything, so what it writes is not for the person. */
    fun isLiveRunAnswered(rawThreadId: String): Boolean = facts(rawThreadId)?.isLiveAnswered == true

    private fun facts(rawThreadId: String): Facts? = synchronized(this) {
        val log = threads[rawThreadId] ?: return null
        log.facts ?: read(log).also { log.facts = it }
    }

    private fun key(runId: String, rest: String) = runId + "\u0000" + rest

    private fun Log.join(first: Long, last: Long) {
        var from = first
        var to = last
        val touching = stretches.entries.filter { (start, end) -> start <= last + 1 && end >= first - 1 }.map { it.key to it.value }
        for ((start, end) in touching) {
            from = minOf(from, start)
            to = maxOf(to, end)
            stretches.remove(start)
        }
        stretches[from] = to
    }

    private fun Log.startAfter(seq: Long) {
        val (start, end) = stretches.floorEntry(seq)?.toPair() ?: return
        stretches.remove(start)
        if (end > seq) stretches[seq + 1] = end
    }

    /** The part of a line this needs, or null. */
    private fun kept(line: JSONObject): JSONObject? = when (line.text("type").lowercase()) {
        "input.accepted", "input.delivered", "run.started", "run.finished", "checkpoint", "user.notified" -> line
        "item.completed" -> line.optJSONObject("item")?.takeIf { it.text("type").equals("assistant_message", ignoreCase = true) }?.let {
            JSONObject().put("type", "answer").put("runId", line.text("runId")).put("id", it.text("id"))
        }
        else -> null
    }

    private class Run {
        val inputs = LinkedHashSet<String>()
        val answered = HashSet<String>()
        var hasResult = false
        val isAnswered get() = hasResult && answered.containsAll(inputs)
    }

    private fun read(log: Log): Facts {
        val hidden = HashSet<String>()
        val told = HashSet<String>()
        val notPerson = HashSet<String>()
        var live: Run? = null
        for ((start, end) in log.stretches) {
            // What a run did in a hole is unknown, so every stretch starts over.
            val runs = HashMap<String, Run>()
            live = null
            for (line in log.lines.subMap(start, true, end, true).values) {
                val runId = line.text("runId")
                when (line.text("type").lowercase()) {
                    "input.accepted" -> if (!LiveGoatCoreClientItemParser.isHumanInputAccepted(line)) notPerson += line.text("inputId")
                    "checkpoint" -> {
                        val fold = line.optJSONObject("fold") ?: continue
                        val steered = fold.optJSONArray("steeredInputs").objects()
                        for (input in fold.optJSONArray("queuedInputs").objects() + steered) {
                            val isPerson = input.optJSONObject("source")?.text("kind") == "user" && input.text("createdBy") != "agent"
                            if (!isPerson) notPerson += input.text("inputId")
                        }
                        val active = fold.text("activeRunId")
                        live = if (active.isEmpty()) null else runs.getOrPut(active) { Run() }
                        live?.inputs?.addAll((fold.optJSONArray("activeRunInputIds").strings() + steered.map { it.text("inputId") }) - notPerson)
                    }
                    "run.started" -> if (runId.isNotEmpty()) {
                        live = runs.getOrPut(runId) { Run() }.also { it.inputs += line.optJSONArray("inputIds").strings() - notPerson }
                    }
                    "run.finished" -> live = null
                    "input.delivered" -> {
                        val run = runs[runId] ?: continue
                        val input = line.text("inputId")
                        if (!line.text("outcome").equals("accepted", ignoreCase = true)) {
                            run.inputs -= input
                            run.answered -= input
                        } else if (input !in notPerson) run.inputs += input
                    }
                    "user.notified" -> {
                        val text = line.text("text")
                        val kind = line.text("kind").lowercase()
                        if (text.isEmpty() || runId.isEmpty() || kind == "notice") continue
                        if (MobileWireFfi.isNoReplySuppressed(text, bot = true) || Beta18NoReplySuppression.isSuppressedSettledAssistant(text)) continue
                        told += key(runId, text)
                        val run = runs[runId] ?: continue
                        if (kind != "result" || !line.text("source").equals("session", ignoreCase = true)) continue
                        run.hasResult = true
                        run.inputs.firstOrNull { it !in run.answered }?.let(run.answered::add)
                    }
                    "answer" -> if (runs[runId]?.isAnswered == true) hidden += key(runId, line.text("id"))
                }
            }
        }
        return Facts(hidden, told, live?.isAnswered == true)
    }

    private fun JSONObject.text(key: String): String = if (isNull(key)) "" else optString(key, "").trim()
    private fun JSONArray?.objects(): List<JSONObject> = if (this == null) emptyList() else (0 until length()).mapNotNull(::optJSONObject)
    private fun JSONArray?.strings(): Set<String> =
        if (this == null) emptySet() else (0 until length()).mapNotNullTo(LinkedHashSet()) { optString(it, "").trim().ifEmpty { null } }
}
