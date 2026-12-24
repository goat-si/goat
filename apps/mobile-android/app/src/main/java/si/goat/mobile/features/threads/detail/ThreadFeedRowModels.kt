package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedActivityOutcome
import si.goat.mobile.features.threads.ThreadFeedCheckpoint
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLineCounts
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadFeedSubagent
import si.goat.mobile.features.threads.ThreadFeedSubagentStatus
import si.goat.mobile.features.threads.ThreadFeedToolAction

/** RN `apps/mobile/src/lib/threadActivity.ts:1121-1773`. */
sealed interface ThreadFeedRow {
    val key: String
    data class Message(
        override val key: String,
        val message: ThreadFeedMessage,
        val showsAssistantMeta: Boolean,
        val canRead: Boolean = false,
        val responseText: String = message.item.body,
        /** Titles the feed itself gives the threads this message comes from, by the id written in it. */
        val sourceTitles: Map<String, String> = emptyMap(),
        /** Threads of this turn that already have a card in the feed. */
        val cardThreadIds: Set<String> = emptySet(),
    ) : ThreadFeedRow
    data class RunFold(
        override val key: String,
        val fold: ThreadFeedRunFold,
        val expanded: Boolean,
        val checkpoint: ThreadFeedCheckpoint? = null,
    ) : ThreadFeedRow
    data class McpApp(override val key: String, val itemId: String, val revision: String?) : ThreadFeedRow
    data class HtmlRender(
        override val key: String,
        val itemId: String,
        val runId: String?,
        val reference: ThreadHtmlRenderReference?,
        val fallbackTitle: String,
        val allowProbedNoRender: Boolean = false,
    ) : ThreadFeedRow
    data class Working(override val key: String, val startedAt: Long?) : ThreadFeedRow
    data class WorkGroup(
        override val key: String,
        val groupId: String,
        val activities: List<ThreadFeedActivity>,
        val summary: String,
        val expanded: Boolean,
        val live: Boolean,
        val hasFailure: Boolean = false,
        val thoughtPreview: String? = null,
        val lineCounts: ThreadFeedLineCounts? = null,
        val glyph: ThreadWorkGlyph = ThreadWorkGlyph.FANOUT,
        /** What [summary] counts, for other languages. */
        val parts: List<ThreadWorkPart> = emptyList(),
    ) : ThreadFeedRow
    data class WorkRow(
        override val key: String,
        val activity: ThreadFeedActivity,
        val standInGroupId: String? = null,
        val live: Boolean = false,
        val expanded: Boolean = false,
        val inlineDiffState: FileChangeInlineDiffState? = null,
    ) : ThreadFeedRow {
        val canExpand: Boolean get() = activity.canExpand
        val failed: Boolean get() = activity.outcome == ThreadFeedActivityOutcome.FAILURE
        val opensChildThreadId: String? get() = activity.notifiedChildThreadId
    }
    data class Subagents(
        override val key: String,
        val subagents: List<ThreadFeedSubagent>,
        val expanded: Boolean = false,
    ) : ThreadFeedRow {
        val header: String get() = "${subagents.size} ${if (subagents.size == 1) "subagent" else "subagents"}"
        val statusCounts: Map<ThreadFeedSubagentStatus, Int> get() = subagents.groupingBy { it.status }.eachCount()
    }
    data class TurnThreadCards(
        override val key: String,
        val runId: String,
        val targets: List<TurnThreadCardTarget>,
    ) : ThreadFeedRow
    /** Sits above a steer whose arrival stopped the work before it. */
    data class CutOffBySteer(override val key: String) : ThreadFeedRow
    data class Thinking(override val key: String, val label: String) : ThreadFeedRow
    data class ErrorRow(override val key: String, val message: String, val usageLimit: Boolean) : ThreadFeedRow
    data class PendingMessage(
        override val key: String,
        val item: OutboxMessageItem,
        val waitReason: String?,
        val canRetry: Boolean,
        val canCancel: Boolean,
    ) : ThreadFeedRow {
        val canEdit: Boolean get() = canCancel && !item.isCreation
    }
}

/** RN `thread-work-log.tsx:1832-1866`. */
enum class ThreadWorkGlyph { FILE, DIFF, CHAT, COMMAND, DEVICE, SEARCH, THOUGHT, FANOUT }

/** RN `thread-work-log.tsx:1832-1866` and `work-log/presentation.ts` group kinds. */
fun threadWorkGlyph(activities: List<ThreadFeedActivity>): ThreadWorkGlyph {
    val actions = activities.filter { it.kind != ThreadFeedItemKind.REASONING }.map { it.action }.toSet()
    if (actions.isEmpty()) return ThreadWorkGlyph.THOUGHT
    val exploration = setOf(ThreadFeedToolAction.READ, ThreadFeedToolAction.LIST, ThreadFeedToolAction.CODE_SEARCH)
    if (actions.size > 1 && actions.all { it in exploration }) return ThreadWorkGlyph.SEARCH
    if (actions.size != 1) return ThreadWorkGlyph.FANOUT
    return when (actions.single()) {
        ThreadFeedToolAction.READ, ThreadFeedToolAction.LIST -> ThreadWorkGlyph.FILE
        ThreadFeedToolAction.EDIT -> ThreadWorkGlyph.DIFF
        ThreadFeedToolAction.THREAD_CREATE -> ThreadWorkGlyph.CHAT
        ThreadFeedToolAction.COMMAND -> ThreadWorkGlyph.COMMAND
        ThreadFeedToolAction.DEVICE -> ThreadWorkGlyph.DEVICE
        ThreadFeedToolAction.BROWSER, ThreadFeedToolAction.SEARCH, ThreadFeedToolAction.CODE_SEARCH ->
            ThreadWorkGlyph.SEARCH
        else -> ThreadWorkGlyph.FANOUT
    }
}

data class ThreadFeedDisclosure(
    val folds: Set<String> = emptySet(),
    val groups: Set<String> = emptySet(),
    val rows: Set<String> = emptySet(),
)
