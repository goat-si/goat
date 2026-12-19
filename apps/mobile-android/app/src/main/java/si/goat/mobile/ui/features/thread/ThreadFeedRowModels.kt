package si.goat.mobile.ui.features.thread

import si.goat.mobile.core.*

/** RN `apps/mobile/src/lib/threadActivity.ts:1121-1773`. */
sealed interface ThreadFeedRow {
    val key: String
    data class Message(override val key: String, val message: ThreadFeedMessage, val showsAssistantMeta: Boolean) : ThreadFeedRow
    data class RunFold(override val key: String, val fold: ThreadFeedRunFold, val expanded: Boolean) : ThreadFeedRow
    data class Working(override val key: String, val startedAt: Long?) : ThreadFeedRow
    data class WorkGroup(override val key: String, val groupId: String, val activities: List<ThreadFeedActivity>, val summary: String, val expanded: Boolean, val live: Boolean) : ThreadFeedRow
    data class WorkRow(override val key: String, val activity: ThreadFeedActivity, val standInGroupId: String? = null, val live: Boolean = false) : ThreadFeedRow
    data class Subagents(override val key: String, val subagents: List<ThreadFeedSubagent>) : ThreadFeedRow
    data class Thinking(override val key: String, val label: String) : ThreadFeedRow
}

data class ThreadFeedDisclosure(val folds: Set<String> = emptySet(), val groups: Set<String> = emptySet(), val rows: Set<String> = emptySet())
