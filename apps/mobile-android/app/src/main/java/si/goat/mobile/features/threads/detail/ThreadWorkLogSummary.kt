package si.goat.mobile.features.threads.detail

import java.util.Locale
import kotlin.math.floor
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedCommandActionType
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedToolAction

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

data class ThreadWorkLogSummary(val summary: String, val hasFailure: Boolean, val parts: List<ThreadWorkPart> = emptyList())

/** RN `packages/client-runtime/src/work-log/presentation.ts:634-930`. */
fun summarizeThreadWork(activities: List<ThreadFeedActivity>): ThreadWorkLogSummary {
    val tools = activities.filter { it.kind != ThreadFeedItemKind.REASONING }
    if (activities.isNotEmpty() && tools.isEmpty()) {
        return ThreadWorkLogSummary(if (activities.size == 1) "Thought" else "Thought (×${activities.size})", false)
    }
    val groups = linkedMapOf<ThreadFeedToolAction, MutableList<ThreadFeedActivity>>()
    tools.forEach { entry ->
        val actions = if (entry.kind == ThreadFeedItemKind.COMMAND_EXECUTION && entry.commandActions.isNotEmpty()) {
            entry.commandActions.map { command ->
                when (command.type) {
                    ThreadFeedCommandActionType.READ -> ThreadFeedToolAction.READ
                    ThreadFeedCommandActionType.LIST -> ThreadFeedToolAction.LIST
                    ThreadFeedCommandActionType.SEARCH -> ThreadFeedToolAction.CODE_SEARCH
                    ThreadFeedCommandActionType.UNKNOWN -> ThreadFeedToolAction.COMMAND
                }
            }.distinct()
        } else listOf(entry.action)
        actions.forEach { action -> groups.getOrPut(action) { mutableListOf() }.add(entry) }
    }
    val explore = setOf(ThreadFeedToolAction.READ, ThreadFeedToolAction.LIST, ThreadFeedToolAction.CODE_SEARCH)
    val mergeExplore = groups.keys.count { it in explore } > 1
    data class Phrase(val index: Int, val priority: Int, val text: String, val entries: List<ThreadFeedActivity>, val parts: List<ThreadWorkPart>)
    fun count(action: ThreadFeedToolAction, entries: List<ThreadFeedActivity>): Int {
        if (action == ThreadFeedToolAction.LIST || action == ThreadFeedToolAction.CODE_SEARCH) {
            val type = if (action == ThreadFeedToolAction.LIST) ThreadFeedCommandActionType.LIST
            else ThreadFeedCommandActionType.SEARCH
            return entries.sumOf { entry ->
                if (entry.commandActions.isEmpty()) 1 else entry.commandActions.count { it.type == type }
            }
        }
        if (action != ThreadFeedToolAction.READ && action != ThreadFeedToolAction.EDIT) return entries.size
        val files = mutableSetOf<String>()
        var withoutFiles = 0
        entries.forEach { entry ->
            if (action == ThreadFeedToolAction.READ && entry.commandActions.isNotEmpty()) {
                entry.commandActions.filter { it.type == ThreadFeedCommandActionType.READ }
                    .forEach { files.add(it.path ?: "") }
            } else if (entry.changedFiles.isEmpty()) {
                withoutFiles++
            } else {
                files.addAll(entry.changedFiles)
            }
        }
        return files.size + withoutFiles
    }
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
    var exploredAdded = false
    groups.entries.forEachIndexed { index, (action, entries) ->
        if (mergeExplore && action in explore) {
            if (exploredAdded) return@forEachIndexed
            exploredAdded = true
            val parts = listOf(
                ThreadFeedToolAction.READ, ThreadFeedToolAction.CODE_SEARCH, ThreadFeedToolAction.LIST,
            ).mapNotNull { kind -> groups[kind]?.let { ThreadWorkPart(kind, count(kind, it)) } }
            val nouns = parts.map { (kind, n) ->
                when (kind) {
                    ThreadFeedToolAction.READ -> noun(n, "file", "files")
                    ThreadFeedToolAction.LIST -> noun(n, "list", "lists")
                    else -> noun(n, "search", "searches")
                }
            }
            val members = groups.filterKeys { it in explore }.values.flatten().map { it.id }.toSet()
            phrases.add(Phrase(
                index, priority(action), "Explored ${nouns.joinToString(", ")}", tools.filter { it.id in members }, parts,
            ))
        } else {
            val n = count(action, entries)
            phrases.add(Phrase(index, priority(action), label(action, n), entries, listOf(ThreadWorkPart(action, n))))
        }
    }
    val chosen = phrases.sortedWith(compareBy<Phrase> { it.priority }.thenBy { it.index }).take(3).sortedBy { it.index }
    val selected = chosen.flatMap { it.entries }.map { it.id }.toSet()
    val remaining = tools.count { it.id !in selected }
    val labels = chosen.map { it.text }.toMutableList()
    if (remaining > 0) labels.add("Performed ${noun(remaining, "other action", "other actions")}")
    val normalized = labels.mapIndexed { index, s -> if (index == 0) s else s.replaceFirstChar { it.lowercase() } }
    val summary = if (normalized.size < 3) normalized.joinToString(" and ")
    else normalized.dropLast(1).joinToString(", ") + ", and " + normalized.last()
    val parts = chosen.flatMap { it.parts } + listOfNotNull(ThreadWorkPart(null, remaining).takeIf { remaining > 0 })
    return ThreadWorkLogSummary(summary, tools.any { it.indicatesFailure }, parts)
}
