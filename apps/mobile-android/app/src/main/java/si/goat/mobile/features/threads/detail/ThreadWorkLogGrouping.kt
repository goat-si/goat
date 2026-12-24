package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadFeedSourceEntry

data class ThreadFeedActivityGroup(val id: String, val createdAt: Long, val runId: String?, val activities: List<ThreadFeedActivity>)
sealed interface ThreadFeedGroupedEntry {
    data class Message(val message: ThreadFeedMessage) : ThreadFeedGroupedEntry
    data class Group(val group: ThreadFeedActivityGroup) : ThreadFeedGroupedEntry
}

/** RN `apps/mobile/src/lib/threadActivityGroups.ts:45-51,57-161`. */
fun groupAdjacentActivities(entries: List<ThreadFeedSourceEntry>): List<ThreadFeedGroupedEntry> {
    val children = mutableMapOf<String, MutableSet<String>>()
    entries.filterIsInstance<ThreadFeedSourceEntry.Activity>().forEach { entry ->
        val activity = entry.activity
        val run = activity.runId
        val subagent = activity.subagent
        if (run != null && subagent != null) {
            val ids = children.getOrPut(run) { mutableSetOf() }
            ids.add(subagent.id)
            subagent.childThreadId?.let(ids::add)
        }
    }
    val result = mutableListOf<ThreadFeedGroupedEntry>()
    val open = mutableListOf<ThreadFeedActivity>()
    fun flush() {
        if (open.isEmpty()) return
        val first = open.first()
        result.add(ThreadFeedGroupedEntry.Group(ThreadFeedActivityGroup(first.id, first.createdAt, first.runId, open.toList())))
        open.clear()
    }
    entries.forEach { entry ->
        when (entry) {
            is ThreadFeedSourceEntry.Message -> {
                val item = entry.message.item
                // The words of an answer that is being written are not in its row yet.
                if (item.body.isBlank() && item.attachments.isEmpty() && !item.isStreaming) return@forEach
                flush()
                result.add(ThreadFeedGroupedEntry.Message(entry.message))
            }
            is ThreadFeedSourceEntry.Activity -> {
                val item = entry.activity
                if (item.kind == ThreadFeedItemKind.DYNAMIC_TOOL && item.runId != null &&
                    item.lifecycle in setOf(ThreadFeedLifecycle.IN_PROGRESS, ThreadFeedLifecycle.COMPLETED) &&
                    !item.indicatesFailure && item.delegatedChildId != null && children[item.runId]?.contains(item.delegatedChildId) == true) return@forEach
                val standalone = item.questionAnswer != null || item.kind in setOf(ThreadFeedItemKind.COMPACTION, ThreadFeedItemKind.HANDOFF, ThreadFeedItemKind.NOTIFICATION) || item.isProminent
                val first = open.firstOrNull()
                if (first != null && (standalone || first.runId != item.runId ||
                    (first.kind == ThreadFeedItemKind.SUBAGENT) != (item.kind == ThreadFeedItemKind.SUBAGENT) ||
                    (item.kind == ThreadFeedItemKind.SUBAGENT && first.subagent?.providerTurnId != item.subagent?.providerTurnId) ||
                    (item.kind != ThreadFeedItemKind.SUBAGENT && first.attemptId != item.attemptId))) flush()
                open.add(item)
                if (standalone || item.inlineAppItemId != null || ThreadHtmlRenderDetector.detect(item) != null) flush()
            }
        }
    }
    flush()
    return result
}
