package si.goat.mobile.ui.features.thread

import java.util.Locale
import kotlin.math.floor
import si.goat.mobile.core.ThreadFeedActivity
import si.goat.mobile.core.ThreadFeedItemKind
import si.goat.mobile.core.ThreadFeedToolAction

/** RN `packages/goat2-client/src/shared/orchestrationTiming.ts:51-69`. */
fun formatThreadWorkDuration(milliseconds: Double): String {
    if (!milliseconds.isFinite() || milliseconds < 0) return "0ms"
    if (milliseconds < 1000) return "${floor(milliseconds + .5).toInt().coerceAtLeast(1)}ms"
    if (milliseconds < 10000) {
        val tenths = floor(milliseconds / 100 + .5) / 10
        return if (tenths >= 10) "10s" else String.format(Locale.ROOT, "%.1fs", tenths)
    }
    val total = floor(milliseconds / 1000 + .5).toLong()
    if (total < 60) return "${total}s"
    val hours = total / 3600
    val minutes = (total % 3600) / 60
    val seconds = total % 60
    return buildList {
        if (hours > 0) add("${hours}h")
        if (minutes > 0) add("${minutes}m")
        if (seconds > 0 || minutes > 0) add("${seconds}s")
    }.joinToString(" ")
}

data class ThreadWorkLogSummary(val summary: String, val hasFailure: Boolean)

/** RN `packages/client-runtime/src/work-log/presentation.ts:634-930`. */
fun summarizeThreadWork(activities: List<ThreadFeedActivity>): ThreadWorkLogSummary {
    val tools = activities.filter { it.kind != ThreadFeedItemKind.REASONING }
    if (activities.isNotEmpty() && tools.isEmpty()) return ThreadWorkLogSummary(if (activities.size == 1) "Thought" else "Thought (×${activities.size})", false)
    val groups = tools.groupBy { it.action }
    val explore = setOf(ThreadFeedToolAction.READ, ThreadFeedToolAction.LIST, ThreadFeedToolAction.CODE_SEARCH)
    val mergeExplore = groups.keys.count { it in explore } > 1
    data class Phrase(val index: Int, val priority: Int, val text: String, val entries: List<ThreadFeedActivity>)
    fun count(action: ThreadFeedToolAction, entries: List<ThreadFeedActivity>): Int =
        if (action == ThreadFeedToolAction.READ || action == ThreadFeedToolAction.EDIT)
            entries.flatMap { it.changedFiles }.toSet().size + entries.count { it.changedFiles.isEmpty() }
        else entries.size
    fun noun(n: Int, one: String, many: String) = "$n ${if (n == 1) one else many}"
    fun label(action: ThreadFeedToolAction, n: Int): String = when (action) {
        ThreadFeedToolAction.READ -> "Read ${noun(n, "file", "files")}"
        ThreadFeedToolAction.LIST -> "Listed files ${noun(n, "time", "times")}"
        ThreadFeedToolAction.EDIT -> "Changed ${noun(n, "file", "files")}"
        ThreadFeedToolAction.COMMAND -> "Ran ${noun(n, "command", "commands")}"
        ThreadFeedToolAction.THREAD_CREATE -> "Created ${noun(n, "thread", "threads")}"
        ThreadFeedToolAction.DEVICE -> "Used device controls ${noun(n, "time", "times")}"
        ThreadFeedToolAction.BROWSER -> "Used browser ${noun(n, "time", "times")}"
        ThreadFeedToolAction.SEARCH -> "Searched the web ${noun(n, "time", "times")}"
        ThreadFeedToolAction.CODE_SEARCH -> "Searched code ${noun(n, "time", "times")}"
        ThreadFeedToolAction.OTHER -> "Used ${noun(n, "tool", "tools")}"
        ThreadFeedToolAction.UPDATE -> "Received ${noun(n, "update", "updates")}"
    }
    fun priority(action: ThreadFeedToolAction) = when (action) {
        ThreadFeedToolAction.COMMAND, ThreadFeedToolAction.EDIT, ThreadFeedToolAction.THREAD_CREATE -> 0
        ThreadFeedToolAction.OTHER, ThreadFeedToolAction.UPDATE -> 2
        else -> 1
    }
    val phrases = mutableListOf<Phrase>()
    groups.entries.forEachIndexed { index, (action, entries) ->
        if (mergeExplore && action in explore) {
            if (phrases.any { it.entries.any { item -> item.action in explore } }) return@forEachIndexed
            val parts = listOf(ThreadFeedToolAction.READ, ThreadFeedToolAction.CODE_SEARCH, ThreadFeedToolAction.LIST).mapNotNull { kind ->
                groups[kind]?.let { list ->
                    val n = count(kind, list)
                    when (kind) {
                        ThreadFeedToolAction.READ -> noun(n, "file", "files")
                        ThreadFeedToolAction.LIST -> noun(n, "list", "lists")
                        else -> noun(n, "search", "searches")
                    }
                }
            }
            phrases.add(Phrase(index, priority(action), "Explored ${parts.joinToString(", ")}", tools.filter { it.action in explore }))
        } else phrases.add(Phrase(index, priority(action), label(action, count(action, entries)), entries))
    }
    val chosen = phrases.sortedWith(compareBy<Phrase> { it.priority }.thenBy { it.index }).take(3).sortedBy { it.index }
    val selected = chosen.flatMap { it.entries }.map { it.id }.toSet()
    val remaining = tools.count { it.id !in selected }
    val labels = chosen.map { it.text }.toMutableList()
    if (remaining > 0) labels.add("Performed ${noun(remaining, "other action", "other actions")}")
    val normalized = labels.mapIndexed { index, s -> if (index == 0) s else s.replaceFirstChar { it.lowercase() } }
    val summary = if (normalized.size < 3) normalized.joinToString(" and ") else normalized.dropLast(1).joinToString(", ") + ", and " + normalized.last()
    return ThreadWorkLogSummary(summary, tools.any { it.indicatesFailure })
}
