package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedAnswerPhase
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadFeedRun
import si.goat.mobile.features.threads.ThreadFeedRunStatus
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary

data class ThreadFeedRunFold(
    val runId: String,
    val createdAt: Long,
    val hiddenEntryIds: Set<String>,
    val label: String,
    val deferredWork: Boolean,
)
private val ThreadFeedGroupedEntry.id: String get() = when (this) {
    is ThreadFeedGroupedEntry.Group -> group.id
    is ThreadFeedGroupedEntry.Message -> message.item.id
}
private val ThreadFeedGroupedEntry.createdAt: Long get() = when (this) {
    is ThreadFeedGroupedEntry.Group -> group.createdAt
    is ThreadFeedGroupedEntry.Message -> message.createdAt
}
private val ThreadFeedGroupedEntry.endedAt: Long get() = when (this) {
    is ThreadFeedGroupedEntry.Group -> group.activities.maxOfOrNull { it.createdAt } ?: group.createdAt
    is ThreadFeedGroupedEntry.Message -> message.updatedAt
}
private val ThreadFeedGroupedEntry.group: ThreadFeedActivityGroup?
    get() = (this as? ThreadFeedGroupedEntry.Group)?.group
private val ThreadFeedGroupedEntry.message: ThreadFeedMessage?
    get() = (this as? ThreadFeedGroupedEntry.Message)?.message
private val ThreadFeedGroupedEntry.user: ThreadFeedMessage?
    get() = message?.takeIf { it.item.kind == ThreadMessageKind.USER }
private val ThreadFeedGroupedEntry.assistant: ThreadFeedMessage?
    get() = message?.takeIf { it.item.kind == ThreadMessageKind.ASSISTANT }
private val ThreadFeedGroupedEntry.isCompaction: Boolean
    get() = group?.activities?.firstOrNull()?.kind == ThreadFeedItemKind.COMPACTION

internal fun isSubstantiveReply(text: String): Boolean {
    val trimmed = text.trim().trim('\uFEFF', '\u0085')
    if (trimmed.codePointCount(0, trimmed.length) >= 260) return true
    return trimmed.lineSequence().any { line ->
        val value = line.trimStart().trimStart('\uFEFF')
        value.startsWith('#') || value.startsWith("```") || value.startsWith('|') ||
            value.startsWith("- ") || value.startsWith("* ") || value.startsWith("+ ") ||
            Regex("^\\d+\\. ").containsMatchIn(value)
    }
}

/** RN `apps/mobile/src/lib/threadActivity.ts:763-791,793-1023` and `threadActivity.toolCallVisibility.ts:71-94`. */
fun deriveRunFolds(
    feed: List<ThreadFeedGroupedEntry>,
    latestRun: ThreadFeedRun?,
    runlessWorkActive: Boolean,
    timingKnown: Boolean = true,
    runBoundaries: List<ThreadRunBoundary> = emptyList(),
): Map<String, ThreadFeedRunFold> {
    data class RunGroup(
        val entries: MutableList<ThreadFeedGroupedEntry> = mutableListOf(),
        val start: Long? = null,
        val steers: MutableList<Pair<Int, ThreadFeedMessage>> = mutableListOf(),
    )
    val promptIndices = mutableMapOf<String, Int>()
    feed.forEachIndexed { index, entry ->
        val user = entry.user
        if (user != null && !user.intent.isSteer && user.runId != null) promptIndices.putIfAbsent(user.runId, index)
    }
    val groups = linkedMapOf<String, RunGroup>()
    val terminals = mutableMapOf<String, String>()
    val interrupted = mutableSetOf<String>()
    val failed = mutableSetOf<String>()
    if (latestRun?.status == ThreadFeedRunStatus.FAILED) failed.add(latestRun.runId)
    var runless: String? = null
    var response: String? = null
    var boundary: Long? = null
    feed.forEachIndexed { index, entry ->
        val user = entry.user
        if (user != null) {
            val runId = user.runId
            val existing = runId?.let { groups[it] }
            if (user.intent.isSteer && existing != null && existing.entries.isNotEmpty()) {
                if (existing.steers.lastOrNull()?.first == existing.entries.size) {
                    existing.steers.removeAt(existing.steers.lastIndex)
                }
                existing.steers.add(existing.entries.size to user)
            }
            boundary = user.createdAt
            runless = if (runId == null) "runless:${user.item.id}" else null
            response = runId ?: runless
            return@forEachIndexed
        }
        val ownRun = entry.message?.runId ?: entry.group?.runId ?: runless ?: return@forEachIndexed
        val run = if (response != null && (promptIndices[ownRun] ?: -1) > index) response!! else ownRun
        val group = groups[run] ?: RunGroup(start = boundary).also { groups[run] = it; boundary = null }
        group.entries.add(entry)
        if (entry.assistant != null) terminals[run] = entry.id
        entry.group?.activities?.forEach { activity ->
            if (activity.kind == ThreadFeedItemKind.RUN_INTERRUPT_RESULT) interrupted.add(run)
            if (activity.isSevereProviderError) failed.add(run)
        }
    }
    val boundaryByRun = runBoundaries.associateBy { it.runId }
    val folds = linkedMapOf<String, ThreadFeedRunFold>()
    for ((runId, group) in groups) {
        val entries = group.entries
        if ((latestRun?.runId == runId && latestRun.isUnsettled) || (runlessWorkActive && runId == runless) ||
            runId in interrupted || runId in failed || entries.any { it.assistant?.item?.isStreaming == true }
        ) continue
        val terminalId = terminals[runId]
        val context = mutableSetOf<String>()
        entries.forEachIndexed { index, entry ->
            if (entry.group?.activities?.none { it.questionAnswer != null } != false) return@forEachIndexed
            val start = group.steers.lastOrNull { it.first <= index }?.first ?: 0
            for (previous in index - 1 downTo start) {
                val candidate = entries[previous]
                if (candidate.group?.activities?.any { it.kind == ThreadFeedItemKind.USER_INPUT_REQUEST } == true) break
                if (candidate.assistant?.item?.isStreaming == false) { context.add(candidate.id); break }
            }
        }
        val visibleCompaction = entries.lastOrNull { it.isCompaction }?.id
        val hidden = entries.filter { entry ->
            val message = entry.assistant
            val retained = message != null && (message.phase == ThreadFeedAnswerPhase.FINAL_ANSWER ||
                (message.phase == null && !message.item.isStreaming &&
                    message.lifecycle == ThreadFeedLifecycle.COMPLETED && isSubstantiveReply(message.item.body)))
            val prominent = entry.group?.activities?.any {
                it.isProminent || it.questionAnswer != null || it.kind == ThreadFeedItemKind.NOTIFICATION ||
                    it.kind == ThreadFeedItemKind.HANDOFF || it.subagent?.status?.isActive == true
            } == true
            entry.id != terminalId && !retained && entry.id !in context && entry.id != visibleCompaction && !prominent
        }.map { it.id }.toSet()
        fun isCoveredThreadCreatedOnly(entry: ThreadFeedGroupedEntry): Boolean {
            val acts = entry.group?.activities ?: return false
            return acts.isNotEmpty() && acts.all {
                it.kind == ThreadFeedItemKind.THREAD_CREATED && it.threadCardTargets.isNotEmpty()
            }
        }
        fun hidesWork(segment: List<ThreadFeedGroupedEntry>) =
            segment.any { it.id in hidden && !it.isCompaction && !isCoveredThreadCreatedOnly(it) }
        if (!hidesWork(entries)) continue
        val first = entries.first()
        val last = entries.last()
        val runBoundary = boundaryByRun[runId]
        val started = (if (latestRun?.runId == runId) latestRun.startedAt else null) ?: runBoundary?.startedAtEpochMs
        val completed = (if (latestRun?.runId == runId) latestRun.completedAt else null) ?: runBoundary?.finishedAtEpochMs
        val elapsed = if (started != null && completed != null) completed - started else {
            maxOf(entries.firstOrNull { it.id == terminalId }?.endedAt ?: last.endedAt, last.endedAt) -
                (group.start ?: first.createdAt)
        }
        val duration = if (!timingKnown) null else formatThreadWorkDuration(elapsed.coerceAtLeast(0).toDouble())
        val stopped = latestRun?.runId == runId &&
            latestRun.status in setOf(ThreadFeedRunStatus.INTERRUPTED, ThreadFeedRunStatus.CANCELLED)
        val label = if (stopped) duration?.let { "You stopped after $it" } ?: "You stopped this response"
        else duration?.let { "Worked for $it" } ?: "Worked"
        data class Segment(val key: String, val entries: List<ThreadFeedGroupedEntry>, val label: String)
        val segments = mutableListOf(
            Segment(runId, entries.subList(0, group.steers.firstOrNull()?.first ?: entries.size), label),
        )
        group.steers.forEachIndexed { index, (start, steer) ->
            val end = group.steers.getOrNull(index + 1)?.first ?: entries.size
            val segment = entries.subList(start, end)
            val segmentElapsed = ((segment.maxOfOrNull { it.endedAt } ?: steer.createdAt) - steer.createdAt)
                .coerceAtLeast(0).toDouble()
            val segmentLabel = if (!timingKnown) "Continued"
            else "Continued for ${formatThreadWorkDuration(segmentElapsed)}"
            segments.add(Segment("$runId:steer:${steer.item.id}", segment, segmentLabel))
        }
        segments.forEach { segment ->
            val anchor = segment.entries.firstOrNull { it.id in hidden }
            if (anchor != null && hidesWork(segment.entries)) {
                folds[anchor.id] = ThreadFeedRunFold(
                    segment.key, anchor.createdAt, segment.entries.map { it.id }.filter { it in hidden }.toSet(),
                    segment.label,
                    segment.entries.any { it.group?.activities?.any(ThreadFeedActivity::deferredWork) == true },
                )
            }
        }
    }
    val covered = folds.values.flatMap { it.hiddenEntryIds }.toSet()
    feed.forEach { entry ->
        if (entry.id !in covered && entry.group?.activities?.any(ThreadFeedActivity::deferredWork) == true)
            folds[entry.id] = ThreadFeedRunFold(
                "deferred-work:${entry.id}", entry.createdAt, setOf(entry.id), "Earlier work", true,
            )
    }
    return folds
}
