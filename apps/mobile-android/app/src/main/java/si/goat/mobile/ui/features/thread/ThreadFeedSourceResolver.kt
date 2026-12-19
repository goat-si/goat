package si.goat.mobile.ui.features.thread

import si.goat.mobile.core.*

/** RN `threadActivity.ts:793-1023`: legacy snapshots are represented as runless turns without known timing. */
object ThreadFeedSourceResolver {
    /** Android snapshot items are newest first; feed entries are chronological. */
    fun resolve(feed: ThreadFeedSource?, items: List<ThreadFeedItem>, isStreaming: Boolean): ThreadFeedSource {
        val chronological = items.asReversed()
        if (feed != null) return merge(feed, chronological)
        val entries = mutableListOf<ThreadFeedSourceEntry>()
        var tick = 0L
        var lastPrompt: Long? = null
        chronological.forEach { item ->
            if (item.kind != ThreadMessageKind.USER) {
                item.toolCall?.let { call ->
                    val lifecycle = when (call.status) {
                        ToolCallStatus.RUNNING -> ThreadFeedLifecycle.IN_PROGRESS
                        ToolCallStatus.SUCCEEDED -> ThreadFeedLifecycle.COMPLETED
                        ToolCallStatus.FAILED -> ThreadFeedLifecycle.FAILED
                    }
                    entries.add(ThreadFeedSourceEntry.Activity(ThreadFeedActivity(
                        id = "${item.id}:tool", createdAt = ++tick, runId = null,
                        kind = ThreadFeedItemKind.DYNAMIC_TOOL, lifecycle = lifecycle,
                        label = call.toolName, callText = call.commandOrPath,
                        detail = call.outputPreview, indicatesFailure = call.status == ToolCallStatus.FAILED,
                    )))
                }
                item.diff?.let { diff ->
                    entries.add(ThreadFeedSourceEntry.Activity(ThreadFeedActivity(
                        id = "${item.id}:diff", createdAt = ++tick, runId = null,
                        kind = ThreadFeedItemKind.FILE_CHANGE, lifecycle = ThreadFeedLifecycle.COMPLETED,
                        action = ThreadFeedToolAction.EDIT, label = diff.filePath,
                        changedFiles = listOf(diff.filePath),
                        lineCounts = ThreadFeedLineCounts(diff.additions, diff.deletions),
                        inlineDiff = diff.hunkLines.joinToString("\n"),
                    )))
                }
            }
            val time = ++tick
            if (item.kind == ThreadMessageKind.USER) lastPrompt = time
            entries.add(ThreadFeedSourceEntry.Message(ThreadFeedMessage(item, runId = null, createdAt = time)))
        }
        return ThreadFeedSource(
            entries, activeWorkStartedAt = if (isStreaming) lastPrompt else null,
            runlessWorkActive = isStreaming, timingKnown = false,
        )
    }

    /** Preserve run, phase and checkpoint metadata when a newer message replaces its feed copy. */
    fun merge(feed: ThreadFeedSource, chronologicalItems: List<ThreadFeedItem>): ThreadFeedSource {
        val latest = chronologicalItems.associateBy { it.id }
        val seen = mutableSetOf<String>()
        val entries = feed.entries.map { entry ->
            if (entry !is ThreadFeedSourceEntry.Message) return@map entry
            seen.add(entry.message.item.id)
            val item = latest[entry.message.item.id] ?: return@map entry
            entry.copy(message = entry.message.copy(item = item))
        }.toMutableList()
        val tail = feed.entries.lastOrNull()?.let {
            when (it) {
                is ThreadFeedSourceEntry.Message -> it.message.updatedAt
                is ThreadFeedSourceEntry.Activity -> it.activity.createdAt
            }
        } ?: 0L
        chronologicalItems.forEachIndexed { position, item ->
            if (item.id in seen) return@forEachIndexed
            val nextId = chronologicalItems.drop(position + 1).firstOrNull { it.id in seen }?.id
            val insertion = if (nextId == null) -1 else entries.indexOfFirst {
                it is ThreadFeedSourceEntry.Message && it.message.item.id == nextId
            }
            val time = if (insertion < 0) tail else when (val next = entries[insertion]) {
                is ThreadFeedSourceEntry.Message -> next.message.createdAt
                is ThreadFeedSourceEntry.Activity -> next.activity.createdAt
            }
            val entry = ThreadFeedSourceEntry.Message(ThreadFeedMessage(item, runId = null, createdAt = time))
            if (insertion < 0) entries.add(entry) else entries.add(insertion, entry)
            seen.add(item.id)
        }
        return feed.copy(entries = entries)
    }
}
