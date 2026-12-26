package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.shownAnswer
import si.goat.mobile.core.rpc.itemsWithGaps
import si.goat.mobile.features.threads.SubagentRunStatus
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedLineCounts
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadFeedRun
import si.goat.mobile.features.threads.ThreadFeedRunStatus
import si.goat.mobile.features.threads.ThreadFeedSource
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadFeedSubagent
import si.goat.mobile.features.threads.ThreadFeedSubagentStatus
import si.goat.mobile.features.threads.ThreadFeedToolAction
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.artifactsByRun

/** RN `threadActivity.ts:793-1023`: legacy snapshots are represented as runless turns without known timing. */
object ThreadFeedSourceResolver {
    fun resolve(snapshot: ThreadDetailSnapshot): ThreadFeedSource =
        resolve(snapshot.feed, withoutWaitingMessages(snapshot), snapshot.isStreaming, snapshot.runBoundaries)
            .copy(outbox = snapshot.outbox)

    /**
     * The log line that accepts a message also makes a feed item. While the message waits in the computer's queue, only its
     * queue row shows it, under the same id. Its turn takes it out of the queue, and then it is a message (web `projectThread.ts:8`).
     * A steer leaves the queue at once and keeps its place between the replies.
     */
    private fun withoutWaitingMessages(snapshot: ThreadDetailSnapshot): List<ThreadFeedItem> {
        val waiting = snapshot.outbox.mapNotNullTo(HashSet()) { entry ->
            entry.id.takeIf { !entry.isInternalDelivery && !entry.intent.isSteer && ThreadControlCoordinator.isServerQueuedInputId(it) }
        }
        val items = snapshot.itemsWithGaps()
        if (waiting.isEmpty()) return items
        return items.filterNot { it.kind == ThreadMessageKind.USER && it.id in waiting }
    }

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
                val answer = ask.shownAnswer()?.text
                if (answer == null && ask.closing == null) continue
                entries.add(ThreadFeedSourceEntry.Activity(ThreadFeedActivity(
                    id = item.id, createdAt = at, runId = item.runId,
                    kind = ThreadFeedItemKind.USER_INPUT_REQUEST, lifecycle = ThreadFeedLifecycle.COMPLETED,
                    label = if (ask.closing != null) ask.question else "Answered questions",
                    questionAnswer = answer, questionClosing = ask.closing, detail = ask.question,
                )))
                continue
            }
            item.subagent?.let { sub ->
                val subStatus = when (sub.status) {
                    SubagentRunStatus.PENDING -> ThreadFeedSubagentStatus.PENDING
                    SubagentRunStatus.RUNNING -> ThreadFeedSubagentStatus.RUNNING
                    SubagentRunStatus.WAITING -> ThreadFeedSubagentStatus.WAITING
                    SubagentRunStatus.IDLE -> ThreadFeedSubagentStatus.IDLE
                    SubagentRunStatus.COMPLETED -> ThreadFeedSubagentStatus.COMPLETED
                    SubagentRunStatus.FAILED -> ThreadFeedSubagentStatus.FAILED
                    SubagentRunStatus.CANCELLED, SubagentRunStatus.INTERRUPTED -> ThreadFeedSubagentStatus.STOPPED
                }
                val lifecycle = when (sub.status) {
                    SubagentRunStatus.PENDING, SubagentRunStatus.RUNNING, SubagentRunStatus.WAITING ->
                        ThreadFeedLifecycle.IN_PROGRESS
                    SubagentRunStatus.COMPLETED -> ThreadFeedLifecycle.COMPLETED
                    SubagentRunStatus.FAILED -> ThreadFeedLifecycle.FAILED
                    SubagentRunStatus.IDLE -> ThreadFeedLifecycle.IDLE
                    SubagentRunStatus.CANCELLED, SubagentRunStatus.INTERRUPTED -> ThreadFeedLifecycle.STOPPED
                }
                val statusLabel = when (sub.status) {
                    SubagentRunStatus.PENDING -> "Pending"
                    SubagentRunStatus.RUNNING -> "Working"
                    SubagentRunStatus.WAITING -> "Waiting"
                    SubagentRunStatus.IDLE -> "Idle"
                    SubagentRunStatus.COMPLETED -> "Done"
                    SubagentRunStatus.FAILED -> "Failed"
                    SubagentRunStatus.CANCELLED, SubagentRunStatus.INTERRUPTED -> "Stopped"
                }
                entries.add(ThreadFeedSourceEntry.Activity(ThreadFeedActivity(
                    id = item.id + ":subagent", createdAt = at, runId = item.runId,
                    kind = ThreadFeedItemKind.SUBAGENT, lifecycle = lifecycle,
                    label = sub.title, detail = sub.detail,
                    subagent = ThreadFeedSubagent(
                        id = sub.subagentId, title = sub.title, status = subStatus,
                        statusLabel = statusLabel, childThreadId = sub.childThreadId,
                        providerId = sub.providerId, modelLabel = sub.modelLabel,
                        detail = sub.detail, startedAt = sub.startedAtEpochMs,
                        completedAt = sub.completedAtEpochMs,
                        isProviderNative = sub.isProviderNative,
                        remoteHost = sub.remoteHost,
                    ),
                )))
            }
            item.toolCall?.let { call ->
                val lifecycle = when {
                    call.itemType == "error" -> if (call.isSevereError) ThreadFeedLifecycle.FAILED else ThreadFeedLifecycle.COMPLETED
                    call.status == ToolCallStatus.RUNNING -> ThreadFeedLifecycle.IN_PROGRESS
                    call.status == ToolCallStatus.SUCCEEDED -> ThreadFeedLifecycle.COMPLETED
                    else -> ThreadFeedLifecycle.FAILED
                }
                val kind = when {
                    call.itemType == "error" || call.isSevereError -> ThreadFeedItemKind.ERROR
                    item.isReasoning || call.itemType == "reasoning" -> ThreadFeedItemKind.REASONING
                    call.itemType == COMPACTION_ITEM_TYPE -> ThreadFeedItemKind.COMPACTION
                    call.itemType == "command_execution" || call.toolName == "shell" -> ThreadFeedItemKind.COMMAND_EXECUTION
                    call.itemType == "file_change" -> ThreadFeedItemKind.FILE_CHANGE
                    call.itemType == "file_search" || call.toolName == "file_search" -> ThreadFeedItemKind.FILE_SEARCH
                    call.itemType == "web_search" || call.toolName == "web_search" -> ThreadFeedItemKind.WEB_SEARCH
                    call.itemType == "thread_created" -> ThreadFeedItemKind.THREAD_CREATED
                    else -> ThreadFeedItemKind.DYNAMIC_TOOL
                }
                val action = when (kind) {
                    ThreadFeedItemKind.COMMAND_EXECUTION -> ThreadFeedToolAction.COMMAND
                    ThreadFeedItemKind.FILE_CHANGE -> ThreadFeedToolAction.EDIT
                    ThreadFeedItemKind.FILE_SEARCH -> ThreadFeedToolAction.CODE_SEARCH
                    ThreadFeedItemKind.WEB_SEARCH -> ThreadFeedToolAction.SEARCH
                    ThreadFeedItemKind.THREAD_CREATED -> ThreadFeedToolAction.THREAD_CREATE
                    else -> ThreadFeedToolAction.OTHER
                }
                val detail = listOfNotNull(
                    call.outputPreview.takeIf(String::isNotBlank),
                    call.errorLog?.takeIf(String::isNotBlank),
                ).distinct().joinToString("\n").ifBlank { null }
                val lineCounts = if (call.additions != null || call.deletions != null) {
                    ThreadFeedLineCounts(call.additions ?: 0, call.deletions ?: 0)
                } else null
                val effectiveCallText = call.commandOrPath.ifBlank {
                    val keepToolNameForRetained = kind == ThreadFeedItemKind.DYNAMIC_TOOL &&
                        (ThreadHtmlRenderDetector.isDirectHtmlRenderToolName(call.toolName) ||
                            ThreadHtmlRenderDetector.isWrapperToolName(call.toolName))
                    if (keepToolNameForRetained) call.toolName else ""
                }
                entries.add(ThreadFeedSourceEntry.Activity(ThreadFeedActivity(
                    id = item.id + ":tool", createdAt = at, runId = item.runId, kind = kind,
                    lifecycle = lifecycle, action = action, label = call.summary.ifBlank { call.toolName },
                    callText = effectiveCallText, detail = detail, exitCode = call.exitCode,
                    lineCounts = lineCounts,
                    commandActions = if (kind == ThreadFeedItemKind.COMMAND_EXECUTION) ThreadItemFactsStore.of(item.id)?.commandActions.orEmpty() else emptyList(),
                    indicatesFailure = call.status == ToolCallStatus.FAILED,
                    isUsageLimit = call.isUsageLimit,
                    inlineAppItemId = item.id.takeIf { item.hasInlineApp },
                    inlineAppRevision = item.revision,
                    crossThreadCall = item.crossThreadCall,
                    wasInterrupted = item.wasInterrupted,
                    isStreaming = kind == ThreadFeedItemKind.REASONING && lifecycle == ThreadFeedLifecycle.IN_PROGRESS,
                )))
            }
            if (item.diff != null || item.kind == ThreadMessageKind.DIFF) {
                val diff = item.diff
                val file = diff?.filePath?.takeIf { it.isNotBlank() } ?: item.authorLabel
                val failed = diff?.status == ToolCallStatus.FAILED
                val lifecycle = when (diff?.status) {
                    ToolCallStatus.FAILED -> ThreadFeedLifecycle.FAILED
                    ToolCallStatus.RUNNING -> ThreadFeedLifecycle.IN_PROGRESS
                    else -> ThreadFeedLifecycle.COMPLETED
                }
                val inlineDiff = if (failed) {
                    null
                } else {
                    diff?.patch?.takeIf { it.isNotBlank() }
                        ?: diff?.hunkLines?.takeIf { it.isNotEmpty() }?.joinToString("\n")
                        ?: if (diff?.patchOmitted == true) null else item.body.takeIf { it.isNotBlank() && it != file }
                }
                val changedFiles = diff?.changedPaths?.takeIf { it.isNotEmpty() } ?: listOf(file)
                val lineCounts = diff?.takeIf { it.hasLineCounts }?.let { ThreadFeedLineCounts(it.additions, it.deletions) }
                entries.add(ThreadFeedSourceEntry.Activity(ThreadFeedActivity(
                    id = item.id + ":diff", createdAt = at, runId = item.runId,
                    kind = ThreadFeedItemKind.FILE_CHANGE, lifecycle = lifecycle,
                    action = ThreadFeedToolAction.EDIT, label = file, changedFiles = changedFiles,
                    lineCounts = lineCounts,
                    detail = if (failed) item.body.takeIf { it.isNotBlank() } else null,
                    inlineDiff = inlineDiff,
                    patchOmitted = !failed && diff?.patchOmitted == true && inlineDiff == null,
                    turnItemId = item.id,
                    indicatesFailure = failed,
                    wasInterrupted = item.wasInterrupted,
                )))
            }
            if (item.kind == ThreadMessageKind.TOOL || item.kind == ThreadMessageKind.DIFF || item.kind == ThreadMessageKind.SUBAGENT) continue
            if (item.kind == ThreadMessageKind.USER) lastPrompt = item.createdAtEpochMs
            val targets = artifacts[item.runId]
            val message = if (item.kind == ThreadMessageKind.ASSISTANT && targets != null) {
                item.copy(artifacts = targets)
            } else item
            val lifecycle = if (item.isStreaming) ThreadFeedLifecycle.IN_PROGRESS else ThreadFeedLifecycle.COMPLETED
            entries.add(
                ThreadFeedSourceEntry.Message(
                    ThreadFeedMessage(
                        item = message,
                        runId = item.runId,
                        intent = item.intent,
                        phase = item.phase,
                        createdAt = at,
                        lifecycle = lifecycle,
                        isUnread = item.waitsToBeRead(run),
                    ),
                ),
            )
        }
        return ThreadFeedSource(
            entries, latestRun = run,
            activeWorkStartedAt = if (run?.isUnsettled == true || isStreaming) run?.startedAt ?: lastPrompt else null,
            isWorking = run?.isUnsettled == true || isStreaming,
            runlessWorkActive = isStreaming && run == null,
            timingKnown = boundaries.isNotEmpty() || items.all { it.createdAtEpochMs != null },
            runBoundaries = boundaries,
        )
    }

    /** A steer waits until the running turn takes it; once that turn ends there is nothing left to wait for. */
    private fun ThreadFeedItem.waitsToBeRead(latestRun: ThreadFeedRun?): Boolean =
        intent.isSteer && readAtEpochMs == null && latestRun?.isUnsettled == true && (runId == null || runId == latestRun.runId)

    /** Preserve run, phase and checkpoint metadata when a newer message replaces its feed copy. */
    fun merge(feed: ThreadFeedSource, chronologicalItems: List<ThreadFeedItem>): ThreadFeedSource {
        val latest = chronologicalItems.associateBy { it.id }
        val seen = mutableSetOf<String>()
        val entries = feed.entries.map { entry ->
            if (entry !is ThreadFeedSourceEntry.Message) return@map entry
            seen.add(entry.message.item.id)
            val item = latest[entry.message.item.id] ?: return@map entry
            entry.copy(
                message = entry.message.copy(
                    item = item,
                    intent = if (item.intent.isSteer) item.intent else entry.message.intent,
                    isUnread = item.waitsToBeRead(feed.latestRun),
                ),
            )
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
            val entry = ThreadFeedSourceEntry.Message(ThreadFeedMessage(
                item, runId = item.runId, intent = item.intent, createdAt = time, isUnread = item.waitsToBeRead(feed.latestRun),
            ))
            if (insertion < 0) entries.add(entry) else entries.add(insertion, entry)
            seen.add(item.id)
        }
        return feed.copy(entries = entries)
    }
}
