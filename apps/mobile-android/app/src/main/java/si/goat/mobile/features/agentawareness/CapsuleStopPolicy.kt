package si.goat.mobile.features.agentawareness

import java.util.Locale
import kotlin.math.max
import kotlin.math.round

/**
 * Capsule status, Stop, and Force stop.
 * Precedence is run-stop, then the working turn, then background work
 * (floating-working-status.ts:470-483, ThreadDetailScreen.tsx:828-847).
 */
object CapsuleStopPolicy {
    const val FORCE_STOP_CONFIRM_TITLE = "Force stop the agent?"
    const val FORCE_STOP_CONFIRM_MESSAGE =
        "It has not answered Stop. Force stop ends the turn and kills the agent's processes, unless other working threads share them."

    /** floating-working-control.tsx:659-672. Whole seconds below one hour, then [formatDuration]. */
    fun workingLabel(startedAtMs: Long, nowMs: Long): String = "Working ${formatWorkingDuration(startedAtMs, nowMs)}"

    fun statusLabel(
        runStop: RunStopState?,
        background: List<BackgroundTask>,
        workingStartedAtMs: Long? = null,
        nowMs: Long = 0,
        backgroundWaiting: Boolean = false,
    ): String? {
        if (runStop != null) {
            return if (runStop.unresponsive) "Not responding to Stop" else "Stopping…"
        }
        if (workingStartedAtMs != null) {
            return workingLabel(workingStartedAtMs, nowMs)
        }
        if (background.isEmpty()) return null
        return backgroundLabel(background, backgroundWaiting)
    }

    fun resolve(
        runStop: RunStopState?,
        background: List<BackgroundTask>,
        stopping: Boolean,
        canOperate: Boolean,
        working: Boolean = false,
    ): CapsuleStopAction? {
        if (runStop != null) {
            if (runStop.unresponsive && runStop.canForceStop && runStop.forceStopSupported) {
                return CapsuleStopAction(
                    kind = CapsuleStopKind.FORCE_STOP,
                    label = if (runStop.forceStopping) "Force stopping..." else "Force stop",
                    accessibilityLabel = "Force stop the agent",
                    enabled = canOperate && !stopping && !runStop.forceStopping && runStop.runId != null,
                    runId = runStop.runId,
                )
            }
            return null
        }
        if (working || background.isEmpty()) return null
        return CapsuleStopAction(
            kind = CapsuleStopKind.BACKGROUND_STOP,
            label = if (stopping) "Stopping..." else "Stop",
            accessibilityLabel = "Stop background work",
            enabled = canOperate && !stopping,
        )
    }

    /** floating-working-status.ts:282-306. Idle parent interrupts subagent children, then itself. */
    fun backgroundStopThreadIds(
        parentThreadId: String,
        parentBusy: Boolean,
        tasks: List<BackgroundTask>,
    ): List<String> {
        if (parentBusy || tasks.isEmpty()) return listOf(parentThreadId)
        val childIds = ArrayList<String>()
        val seen = hashSetOf(parentThreadId)
        for (task in tasks) {
            val childId = task.childThreadId
            if (task.kind == "subagent" && childId != null && seen.add(childId)) {
                childIds += childId
            }
        }
        return childIds + parentThreadId
    }

    /** apps/mobile/src/features/threads/floating-working-status.ts:309-331 and ThreadDetailScreen.tsx:746-756. */
    fun stopFailureSummary(outcomes: List<StopOutcome>): String? {
        val failures = outcomes.filter { !it.success && !it.interrupted }
        if (failures.isEmpty()) return null
        if (outcomes.size <= 1) return failures.first().detail?.takeIf { it.isNotBlank() } ?: "Try again."
        val stoppedCount = outcomes.count { it.success }
        val failedList = failures.joinToString("; ") { entry ->
            val detail = entry.detail?.trim().orEmpty()
            if (detail.isEmpty()) entry.label else "${entry.label}: $detail"
        }
        return if (stoppedCount > 0) {
            "Stopped $stoppedCount of ${outcomes.size}; could not stop $failedList"
        } else {
            "Could not stop $failedList"
        }
    }

    private data class KindNoun(val order: Int, val singular: String, val plural: String)

    private val kindNouns = mapOf(
        "subagent" to KindNoun(0, "subagent", "subagents"),
        "command" to KindNoun(1, "command", "commands"),
        "monitor" to KindNoun(2, "monitor", "monitors"),
        "background_task" to KindNoun(3, "background task", "background tasks"),
    )

    private fun noun(kind: String): KindNoun =
        kindNouns[kind] ?: KindNoun(4, kind, if (kind.endsWith("s")) kind else "${kind}s")

    private val pullRequestWatchLabel = Regex("^Watching pull request (#\\d+)$", RegexOption.IGNORE_CASE)

    /** apps/mobile/src/features/threads/floating-working-status.ts:159-165. */
    fun isPullRequestWatchTaskId(taskId: String): Boolean = taskId.startsWith("pull-request-watch:")

    /** packages/client-runtime/src/state/threadExecution.ts:792-841. */
    data class BackgroundPresentation(
        val title: String,
        val items: List<BackgroundTask>,
        val waiting: Boolean,
    )

    fun presentBackground(tasks: List<BackgroundTask>, waiting: Boolean): BackgroundPresentation {
        val sorted = tasks.map { task ->
            val trimmed = task.label.trim()
            val normalizedLabel = if (trimmed.isEmpty()) noun(task.kind).singular else trimmed
            if (normalizedLabel == task.label) task else task.copy(label = normalizedLabel)
        }.sortedWith(compareBy { noun(it.kind).order })
        return BackgroundPresentation(
            title = presentationTitle(sorted, waiting),
            items = sorted,
            waiting = waiting,
        )
    }

    /** apps/mobile/src/features/threads/floating-working-status.ts:219-227. */
    fun primaryBackgroundTask(items: List<BackgroundTask>): BackgroundTask? =
        items.firstOrNull { it.kind == "subagent" }
            ?: items.firstOrNull { isPullRequestWatchTaskId(it.id) }
            ?: items.firstOrNull()

    private fun compactBackgroundLabel(label: String): String {
        val match = pullRequestWatchLabel.matchEntire(label) ?: return label
        return "PR ${match.groupValues[1]}"
    }

    /** threadExecution.ts:794-842 plus floating-working-status.ts:211-248. */
    internal fun backgroundLabel(tasks: List<BackgroundTask>, waiting: Boolean): String {
        val items = tasks.sortedWith(compareBy { noun(it.kind).order })
        val title = presentationTitle(items, waiting)
        val primary = primaryBackgroundTask(items) ?: return title
        val primaryLabel = compactBackgroundLabel(primary.label)
        val unnamed = primaryLabel == primary.kind ||
            (primary.kind == "background_task" && primaryLabel == "background task")
        if (unnamed) return title
        val prefix = if (waiting) "Waiting" else "Running"
        val extra = items.size - 1
        return if (extra > 0) "$prefix · $primaryLabel +$extra" else "$prefix · $primaryLabel"
    }

    private fun presentationTitle(items: List<BackgroundTask>, waiting: Boolean): String {
        if (items.size == 1) {
            val only = items.first()
            val singular = noun(only.kind).singular
            if (only.label != singular) {
                return "${if (waiting) "Waiting" else "Running"} · ${only.label}"
            }
            return if (waiting) "Waiting on a $singular" else "Running a $singular"
        }
        val counts = LinkedHashMap<String, Int>()
        for (item in items) counts[item.kind] = (counts[item.kind] ?: 0) + 1
        val groups = counts.map { (kind, count) ->
            val words = noun(kind)
            "$count ${if (count == 1) words.singular else words.plural}"
        }
        return "${if (waiting) "Waiting on" else "Running"} ${joinWithAnd(groups)}"
    }

    private fun joinWithAnd(parts: List<String>): String {
        if (parts.size <= 1) return parts.joinToString("")
        return parts.dropLast(1).joinToString(", ") + " and " + parts.last()
    }

    /** orchestrationTiming.ts:51-69. */
    fun formatDuration(durationMs: Long): String {
        if (durationMs < 0) return "0ms"
        if (durationMs < 1_000) return "${max(1L, round(durationMs.toDouble()).toLong())}ms"
        if (durationMs < 10_000) {
            val tenths = round(durationMs / 100.0) / 10.0
            if (tenths >= 10.0) return "10s"
            return String.format(Locale.US, "%.1fs", tenths)
        }
        val totalSeconds = round(durationMs / 1_000.0).toLong()
        if (totalSeconds < 60) return "${totalSeconds}s"
        val hours = totalSeconds / 3_600
        val minutes = (totalSeconds % 3_600) / 60
        val seconds = totalSeconds % 60
        val parts = ArrayList<String>(3)
        if (hours > 0) parts += "${hours}h"
        if (minutes > 0) parts += "${minutes}m"
        if (seconds > 0 || minutes > 0) parts += "${seconds}s"
        return parts.joinToString(" ")
    }

    private fun formatWorkingDuration(startedAtMs: Long, nowMs: Long): String {
        if (nowMs <= startedAtMs) return "0s"
        val totalSeconds = (nowMs - startedAtMs) / 1_000
        if (totalSeconds < 60) return "${totalSeconds}s"
        if (totalSeconds >= 3_600) return formatDuration(totalSeconds * 1_000)
        val minutes = totalSeconds / 60
        val seconds = (totalSeconds % 60).toString().padStart(2, '0')
        return "${minutes}m ${seconds}s"
    }
}
