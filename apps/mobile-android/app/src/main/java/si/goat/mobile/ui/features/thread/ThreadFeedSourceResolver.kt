package si.goat.mobile.ui.features.thread

import si.goat.mobile.core.*

/** RN `threadActivity.ts:793-1023`: legacy snapshots are represented as runless turns without known timing. */
object ThreadFeedSourceResolver {
    fun resolve(snapshot: ThreadDetailSnapshot): ThreadFeedSource =
        resolve(snapshot.feed, snapshot.items, snapshot.isStreaming, snapshot.runBoundaries)
            .copy(outbox = snapshot.outbox)

    /** #6558 pages are newest first. Use run boundaries for timing and never render request payloads as prose. */
    fun resolve(
        feed: ThreadFeedSource?,
        items: List<ThreadFeedItem>,
        isStreaming: Boolean,
        boundaries: List<ThreadRunBoundary> = emptyList(),
    ): ThreadFeedSource {
        val chronological = items.asReversed()
        if (feed != null) return merge(feed, chronological.filter { it.ask == null && it.approval == null })
        val entries = mutableListOf<ThreadFeedSourceEntry>()
        val lastRun = items.firstNotNullOfOrNull { it.runId }
        val latest = boundaries.lastOrNull { it.runId == lastRun } ?: boundaries.lastOrNull()
        val run = latest?.let {
            val active = it.finishedAtEpochMs == null
            ThreadFeedRun(
                it.runId, if (active) ThreadFeedRunStatus.RUNNING else ThreadFeedRunStatus.COMPLETED,
                it.startedAtEpochMs, it.finishedAtEpochMs, turnEnded = !active,
            )
        } ?: lastRun?.takeIf { isStreaming }?.let { ThreadFeedRun(it, ThreadFeedRunStatus.RUNNING) }
        val artifacts = chronological.artifactsByRun()
        var lastPrompt: Long? = null
        for (item in chronological) {
            val at = item.createdAtEpochMs ?: 0L
            val ask = item.ask
            if (item.approval != null) continue
            if (ask != null) {
                val answer = ask.selectedAnswer?.takeUnless { it == "Dismissed" } ?: continue
                entries.add(ThreadFeedSourceEntry.Activity(ThreadFeedActivity(
                    id = item.id, createdAt = at, runId = item.runId,
                    kind = ThreadFeedItemKind.USER_INPUT_REQUEST, lifecycle = ThreadFeedLifecycle.COMPLETED,
                    label = "Answered questions", questionAnswer = answer, detail = ask.question,
                )))
                continue
            }
            item.toolCall?.let { call ->
                val lifecycle = when (call.status) {
                    ToolCallStatus.RUNNING -> ThreadFeedLifecycle.IN_PROGRESS
                    ToolCallStatus.SUCCEEDED -> ThreadFeedLifecycle.COMPLETED
                    ToolCallStatus.FAILED -> ThreadFeedLifecycle.FAILED
                }
                val kind = when {
                    item.isReasoning -> ThreadFeedItemKind.REASONING
                    call.toolName == "shell" -> ThreadFeedItemKind.COMMAND_EXECUTION
                    call.toolName == "file_search" -> ThreadFeedItemKind.FILE_SEARCH
                    call.toolName == "web_search" -> ThreadFeedItemKind.WEB_SEARCH
                    else -> ThreadFeedItemKind.DYNAMIC_TOOL
                }
                val action = when (kind) {
                    ThreadFeedItemKind.COMMAND_EXECUTION -> ThreadFeedToolAction.COMMAND
                    ThreadFeedItemKind.FILE_SEARCH -> ThreadFeedToolAction.CODE_SEARCH
                    ThreadFeedItemKind.WEB_SEARCH -> ThreadFeedToolAction.SEARCH
                    else -> ThreadFeedToolAction.OTHER
                }
                entries.add(ThreadFeedSourceEntry.Activity(ThreadFeedActivity(
                    id = item.id + ":tool", createdAt = at, runId = item.runId, kind = kind,
                    lifecycle = lifecycle, action = action, label = call.summary.ifBlank { call.toolName },
                    callText = call.commandOrPath, detail = call.outputPreview,
                    indicatesFailure = call.status == ToolCallStatus.FAILED,
                    inlineAppItemId = item.id.takeIf { item.hasInlineApp },
                    inlineAppRevision = item.revision,
                )))
            }
            if (item.diff != null || item.kind == ThreadMessageKind.DIFF) {
                val diff = item.diff
                val file = diff?.filePath ?: item.authorLabel
                entries.add(ThreadFeedSourceEntry.Activity(ThreadFeedActivity(
                    id = item.id + ":diff", createdAt = at, runId = item.runId,
                    kind = ThreadFeedItemKind.FILE_CHANGE, lifecycle = ThreadFeedLifecycle.COMPLETED,
                    action = ThreadFeedToolAction.EDIT, label = file, changedFiles = listOf(file),
                    lineCounts = diff?.let { ThreadFeedLineCounts(it.additions, it.deletions) },
                    inlineDiff = diff?.hunkLines?.joinToString("\n") ?: item.body,
                )))
            }
            if (item.kind == ThreadMessageKind.TOOL || item.kind == ThreadMessageKind.DIFF) continue
            if (item.kind == ThreadMessageKind.USER) lastPrompt = item.createdAtEpochMs
            val targets = artifacts[item.runId]
            val message = if (item.kind == ThreadMessageKind.ASSISTANT && targets != null) {
                item.copy(artifacts = targets)
            } else item
            entries.add(ThreadFeedSourceEntry.Message(ThreadFeedMessage(message, runId = item.runId, createdAt = at)))
        }
        return ThreadFeedSource(
            entries, latestRun = run,
            activeWorkStartedAt = if (run?.isUnsettled == true || isStreaming) run?.startedAt ?: lastPrompt else null,
            runlessWorkActive = isStreaming && run == null,
            timingKnown = boundaries.isNotEmpty() || items.all { it.createdAtEpochMs != null },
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
