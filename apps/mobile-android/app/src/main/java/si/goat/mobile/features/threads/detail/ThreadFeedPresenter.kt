package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadFeedActivityOutcome
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedLineCounts
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadFeedRunStatus
import si.goat.mobile.features.threads.ThreadFeedSource
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadMessageKind

/** RN `apps/mobile/src/lib/threadActivity.ts:1121-1773`, `threadLiveFold.ts:8-74`. */
object ThreadFeedPresenter {
    private val THOUGHT_PREVIEW_TRIM_REGEX = Regex("^[#*\\s]+|[*\\s]+$")
    private val OUTSIDE_WORKING_KINDS = setOf(
        ThreadFeedItemKind.NOTIFICATION,
        ThreadFeedItemKind.HANDOFF,
        ThreadFeedItemKind.COMPACTION,
    )
    private val TERMINAL_VISIBLE_LIFECYCLES = setOf(
        ThreadFeedLifecycle.STOPPED,
        ThreadFeedLifecycle.DECLINED,
        ThreadFeedLifecycle.IDLE,
    )

    fun rows(source: ThreadFeedSource, disclosure: ThreadFeedDisclosure): List<ThreadFeedRow> = rows(source, disclosure, ThreadWorkGroupNames())

    internal fun rows(source: ThreadFeedSource, disclosure: ThreadFeedDisclosure, names: ThreadWorkGroupNames): List<ThreadFeedRow> {
        val grouped = groupAdjacentActivities(source.entries).named(names)
        val crossThreads = CrossThreadFeed.of(source.entries)
        val turnThreadTargetsByRun = crossThreads.targetsByRun
        val coveredTargetIdsByRun = turnThreadTargetsByRun.mapValues { (_, list) ->
            list.mapTo(HashSet(list.size)) { it.threadId }
        }
        val emittedTurnCardRuns = HashSet<String>()
        val lastGroupedIndexByRun = HashMap<String, Int>()
        grouped.forEachIndexed { idx, entry ->
            val run = when (entry) {
                is ThreadFeedGroupedEntry.Message -> entry.message.runId
                is ThreadFeedGroupedEntry.Group -> entry.group.runId
            }?.takeIf { it.isNotBlank() }
            val isUserPrompt = entry is ThreadFeedGroupedEntry.Message && entry.message.item.kind == ThreadMessageKind.USER
            if (!isUserPrompt && run != null) {
                lastGroupedIndexByRun[run] = idx
            }
        }
        val folds = deriveRunFolds(grouped, source.latestRun, source.runlessWorkActive, source.timingKnown, source.runBoundaries)
        val hidden = folds.values.filter { it.runId !in disclosure.folds }.flatMap { it.hiddenEntryIds }.toSet()
        val lastReplies = mutableMapOf<String, String>()
        var runless: String? = null
        grouped.forEach { entry ->
            val message = (entry as? ThreadFeedGroupedEntry.Message)?.message ?: return@forEach
            if (message.item.kind == ThreadMessageKind.USER) {
                runless = if (message.runId == null) "runless:${message.item.id}" else null
            } else if (message.item.kind == ThreadMessageKind.ASSISTANT) {
                (message.runId ?: runless)?.let { lastReplies[it] = message.item.id }
            }
        }
        val activeRun = source.latestRun?.takeIf { it.isUnsettled }?.runId
        val failedRuns = grouped.mapNotNull { entry ->
            (entry as? ThreadFeedGroupedEntry.Group)?.group?.takeIf { group ->
                group.activities.any { it.isSevereProviderError }
            }?.runId
        }.toMutableSet()
        source.latestRun?.takeIf { it.status == ThreadFeedRunStatus.FAILED }?.let { failedRuns.add(it.runId) }
        val working = source.isWorking && source.latestRun?.status != ThreadFeedRunStatus.PREPARING
        val result = mutableListOf<ThreadFeedRow>()
        var workingInserted = false
        var workingReady = activeRun != null && grouped.none { entry ->
            entry is ThreadFeedGroupedEntry.Message && entry.message.runId == activeRun &&
                entry.message.item.kind == ThreadMessageKind.USER
        }
        grouped.forEachIndexed { entryIndex, entry ->
            val id = when (entry) {
                is ThreadFeedGroupedEntry.Message -> entry.message.item.id
                is ThreadFeedGroupedEntry.Group -> entry.group.id
            }
            val run = when (entry) {
                is ThreadFeedGroupedEntry.Message -> entry.message.runId
                is ThreadFeedGroupedEntry.Group -> entry.group.runId
            }
            val runKey = run?.takeIf { it.isNotBlank() }
            val isPrompt = entry is ThreadFeedGroupedEntry.Message &&
                entry.message.item.kind == ThreadMessageKind.USER
            val matchesRun = run == activeRun && (activeRun != null || source.runlessWorkActive)
            val outside = entry is ThreadFeedGroupedEntry.Group && entry.group.activities.any { activity ->
                activity.isProminent || activity.questionAnswer != null ||
                    activity.kind in OUTSIDE_WORKING_KINDS || activity.subagent?.status?.isActive == true
            }
            if (isPrompt && matchesRun) workingReady = true
            if (working && !workingInserted && matchesRun && workingReady && !isPrompt && !outside) {
                result.add(ThreadFeedRow.Working("working:${activeRun ?: "runless"}", source.activeWorkStartedAt))
                workingInserted = true
            }
            folds[id]?.let { fold ->
                val checkpoint = source.entries.asSequence().filterIsInstance<ThreadFeedSourceEntry.Message>()
                    .mapNotNull { it.message.checkpoint }.lastOrNull { it.runId == fold.runId }
                result.add(
                    ThreadFeedRow.RunFold("run-fold:${fold.runId}", fold, fold.runId in disclosure.folds, checkpoint),
                )
            }
            // RN renderFeedEntry.tsx:115-224 & iOS ThreadFeedRetainedItemView.swift:
            // Retained html.render and MCP app cards stay visible even inside a collapsed work turn.
            val groupActivities = (entry as? ThreadFeedGroupedEntry.Group)?.group?.activities.orEmpty()
            val app = groupActivities.lastOrNull()
            val appRow = app?.inlineAppItemId?.let { ThreadFeedRow.McpApp("mcp-app:$it", it, app.inlineAppRevision) }
            val htmlRenderRows = groupActivities.mapNotNull { activity ->
                ThreadHtmlRenderDetector.detect(activity)?.let { candidate ->
                    val runPart = candidate.runId?.takeIf { it.isNotBlank() }?.let { "$it:" }.orEmpty()
                    ThreadFeedRow.HtmlRender(
                        key = "html-render:$runPart${candidate.itemId}",
                        itemId = candidate.itemId,
                        runId = candidate.runId,
                        reference = candidate.reference,
                        fallbackTitle = candidate.fallbackTitle,
                        allowProbedNoRender = candidate.allowProbedNoRender,
                    )
                }
            }
            if (id in hidden) {
                if (htmlRenderRows.isNotEmpty()) result.addAll(htmlRenderRows)
                if (appRow != null) result.add(appRow)
                if (!isPrompt && runKey != null && lastGroupedIndexByRun[runKey] == entryIndex) {
                    val targets = turnThreadTargetsByRun[runKey]
                    if (!targets.isNullOrEmpty() && emittedTurnCardRuns.add(runKey)) {
                        result.add(ThreadFeedRow.TurnThreadCards("thread-cards:run:$runKey", runKey, targets))
                    }
                }
                return@forEachIndexed
            }
            when (entry) {
                is ThreadFeedGroupedEntry.Message -> {
                    val message = entry.message
                    val settled = message.item.kind == ThreadMessageKind.ASSISTANT && !message.item.isStreaming &&
                        (activeRun == null || message.runId != activeRun) && message.item.id in lastReplies.values
                    val checkpointOnFold = message.checkpoint != null && folds.values.any {
                        it.runId == message.checkpoint.runId
                    }
                    if (isPrompt && message.intent.isSteer && cutOffBefore(grouped, entryIndex, message.runId)) {
                        result.add(ThreadFeedRow.CutOffBySteer("cut-off:${message.item.id}"))
                    }
                    val presentedMessage = if (checkpointOnFold) message.copy(checkpoint = null) else message
                    result.add(ThreadFeedRow.Message(
                        "message:${message.item.id}", presentedMessage, settled,
                        sourceTitles = crossThreads.titlesFor(message.item),
                        cardThreadIds = if (settled) runKey?.let { coveredTargetIdsByRun[it] }.orEmpty() else emptySet(),
                    ))
                    // Desktop attachTurnThreadCards (turnThreadTargets.ts:127-170) & RN TurnThreadCards:
                    // Attach inline child/launch cards right after each turn's closing assistant answer.
                    if (settled && runKey != null) {
                        val targets = turnThreadTargetsByRun[runKey]
                        if (!targets.isNullOrEmpty() && emittedTurnCardRuns.add(runKey)) {
                            result.add(
                                ThreadFeedRow.TurnThreadCards(
                                    key = "thread-cards:${message.item.id}",
                                    runId = runKey,
                                    targets = targets,
                                ),
                            )
                        }
                    }
                }
                is ThreadFeedGroupedEntry.Group -> {
                    val coveredIds = runKey?.let { coveredTargetIdsByRun[it] }.orEmpty()
                    val filteredActivities = entry.group.activities.filterNot { act ->
                        act.kind == ThreadFeedItemKind.THREAD_CREATED &&
                            act.crossThreadCall?.targets?.all { it.threadId in coveredIds } == true
                    }
                    if (filteredActivities.isNotEmpty()) {
                        val filteredGroup = if (filteredActivities.size == entry.group.activities.size) {
                            entry.group
                        } else {
                            entry.group.copy(activities = filteredActivities)
                        }
                        if (filteredGroup.runId in failedRuns || filteredGroup.activities.any { it.isSevereProviderError }) {
                            filteredGroup.activities.forEach { activity ->
                                if (activity.isSevereProviderError) {
                                    result.add(ThreadFeedRow.ErrorRow(
                                        "error:${activity.id}", activity.detail ?: activity.label, activity.isUsageLimit,
                                    ))
                                } else {
                                    result.add(ThreadFeedRow.WorkRow("work-row:${activity.id}", activity, expanded = activity.id in disclosure.rows))
                                }
                            }
                        } else {
                            appendGroup(result, filteredGroup, disclosure, activeRun, working)
                        }
                    }
                }
            }
            if (htmlRenderRows.isNotEmpty()) result.addAll(htmlRenderRows)
            if (appRow != null) result.add(appRow)
            // If this run has no closing assistant answer (live, failed, or tool-only), attach its
            // TurnThreadCards chronologically at the run's last entry.
            if (!isPrompt && runKey != null && lastGroupedIndexByRun[runKey] == entryIndex) {
                val targets = turnThreadTargetsByRun[runKey]
                if (!targets.isNullOrEmpty() && emittedTurnCardRuns.add(runKey)) {
                    result.add(ThreadFeedRow.TurnThreadCards("thread-cards:run:$runKey", runKey, targets))
                }
            }
        }
        if (working && !workingInserted) {
            result.add(ThreadFeedRow.Working("working:${activeRun ?: "runless"}", source.activeWorkStartedAt))
        }
        // Any run with thread targets that hasn't emitted a closing assistant answer yet still surfaces its cards.
        for ((runKey, targets) in turnThreadTargetsByRun) {
            if (targets.isNotEmpty() && emittedTurnCardRuns.add(runKey)) {
                result.add(
                    ThreadFeedRow.TurnThreadCards(
                        key = "thread-cards:run:$runKey",
                        runId = runKey,
                        targets = targets,
                    ),
                )
            }
        }
        val streaming = (result.lastOrNull() as? ThreadFeedRow.Message)?.message?.item?.isStreaming == true
        val liveActivity = result.any { row ->
            (row is ThreadFeedRow.WorkGroup && row.live) || (row is ThreadFeedRow.WorkRow && row.live)
        }
        if (working && source.latestRun?.turnEnded != true && !streaming && !liveActivity) {
            // RN threadActivity.ts:1469-1488 counts only subagents at the active run's tail.
            var waiting = 0
            for (entry in grouped.asReversed()) {
                if (entry is ThreadFeedGroupedEntry.Message && entry.message.runId == activeRun &&
                    entry.message.item.kind == ThreadMessageKind.ASSISTANT && !entry.message.item.isStreaming
                ) continue
                val group = (entry as? ThreadFeedGroupedEntry.Group)?.group ?: break
                if (activeRun == null || group.runId != activeRun ||
                    group.activities.any { it.kind != ThreadFeedItemKind.SUBAGENT }
                ) break
                waiting += group.activities.count { it.subagent?.status?.isActive == true }
            }
            val label = when (waiting) {
                0 -> "Thinking"
                1 -> "Waiting on a subagent"
                else -> "Waiting on $waiting subagents"
            }
            result.add(ThreadFeedRow.Thinking("live-activity-row", label))
        }
        // RN PendingMessageWaitReason.tsx:125-136; the native outbox has queued/sending/failed states.
        // Suppress outbox items whose server echo already landed in this snapshot to prevent double photo flashes.
        val shownIds = result.mapNotNullTo(HashSet()) { (it as? ThreadFeedRow.Message)?.message?.item?.id }
        source.outbox.mapNotNull { it.delivery }.filter { it.id !in shownIds }.forEach { delivery ->
            result.add(ThreadFeedRow.Message(
                "message:${delivery.id}", ThreadFeedMessage(delivery, delivery.runId, createdAt = delivery.createdAtEpochMs ?: 0L), false,
                sourceTitles = crossThreads.titlesFor(delivery),
            ))
        }
        suppressEchoedOutboxItems(result, source.outbox.filterNot { it.isInternalDelivery }).forEach { item ->
            result.add(ThreadFeedRow.PendingMessage(
                "pending:${item.id}", item, item.errorReason.takeUnless { isDeliveryUnconfirmed(item) },
                canRetry = item.errorReason == "Attachment upload failed. Retry to send this message.",
                canCancel = item.status != OutboxStatus.SENDING,
            ))
        }
        // RN IsolatedFeedEntry.tsx:12-47 joins visible assistant segments for the terminal footer.
        val segments = result.filterIsInstance<ThreadFeedRow.Message>()
            .filter { it.message.item.kind == ThreadMessageKind.ASSISTANT && it.message.runId != null }
            .groupBy { it.message.runId }
        return result.map { row ->
            if (row !is ThreadFeedRow.Message || !row.showsAssistantMeta || row.message.runId == null) {
                return@map row
            }
            val responseText = segments[row.message.runId].orEmpty().map { it.message.item.body.trim() }
                .filter { it.isNotEmpty() }.joinToString("\n\n").ifEmpty { row.message.item.body }
            // RN thread-feed/assistantReader.ts:6-18 gates Read on the complete visible response.
            val canRead = row.message.lifecycle == ThreadFeedLifecycle.COMPLETED &&
                row.message.runId !in failedRuns && responseText.length >= 800
            row.copy(canRead = canRead, responseText = responseText)
        }
    }

    private fun List<ThreadFeedGroupedEntry>.named(names: ThreadWorkGroupNames): List<ThreadFeedGroupedEntry> {
        names.begin()
        return map { entry ->
            if (entry !is ThreadFeedGroupedEntry.Group) entry
            else entry.copy(group = entry.group.copy(id = names.nameOf(entry.group.activities.map { it.id })))
        }
    }

    private fun cutOffBefore(grouped: List<ThreadFeedGroupedEntry>, steerIndex: Int, runId: String?): Boolean =
        when (val previous = grouped.getOrNull(steerIndex - 1)) {
            is ThreadFeedGroupedEntry.Group -> previous.group.runId == runId && previous.group.activities.any { it.wasInterrupted }
            is ThreadFeedGroupedEntry.Message -> previous.message.runId == runId && previous.message.item.wasInterrupted
            null -> false
        }

    private fun appendGroup(
        result: MutableList<ThreadFeedRow>,
        group: ThreadFeedActivityGroup,
        disclosure: ThreadFeedDisclosure,
        activeRun: String?,
        working: Boolean,
    ) {
        if (group.activities.firstOrNull()?.kind == ThreadFeedItemKind.SUBAGENT) {
            val subagentKey = "subagents:${group.id}"
            result.add(
                ThreadFeedRow.Subagents(
                    key = subagentKey,
                    subagents = group.activities.mapNotNull { it.subagent },
                    expanded = subagentKey in disclosure.groups,
                ),
            )
            return
        }
        val visible = group.activities.filter { item ->
            item.isProminent || item.lifecycle in TERMINAL_VISIBLE_LIFECYCLES ||
                !(item.kind.isToolLike && item.outcome == ThreadFeedActivityOutcome.NEUTRAL) ||
                (working && item.lifecycle == ThreadFeedLifecycle.IN_PROGRESS && item.runId == activeRun)
        }
        if (visible.isEmpty()) return
        val id = "work-group:${group.id}"
        val active = visible.lastOrNull {
            working && it.lifecycle == ThreadFeedLifecycle.IN_PROGRESS && it.runId == activeRun
        }
        val live = active != null
        if (visible.size == 1 && visible[0].kind != ThreadFeedItemKind.REASONING) {
            result.add(ThreadFeedRow.WorkRow(
                "work-toggle:$id", visible[0], id, live, expanded = visible[0].id in disclosure.rows,
            ))
            return
        }
        val expanded = id in disclosure.groups
        val finished = if (live) null else summarizeThreadWork(visible)
        val summary = finished?.summary ?: run {
            val last = active ?: visible.last()
            last.liveLabel ?: if (last.kind == ThreadFeedItemKind.REASONING) "Thinking" else last.label
        }
        val thought = visible.lastOrNull { it.kind == ThreadFeedItemKind.REASONING && it.isStreaming }
            ?.detail?.lineSequence()?.firstOrNull()?.trim()?.replace(THOUGHT_PREVIEW_TRIM_REGEX, "")
        val counts = visible.mapNotNull { it.lineCounts }
        val lineCounts = counts.takeIf { it.isNotEmpty() }?.let {
            ThreadFeedLineCounts(it.sumOf { count -> count.additions }, it.sumOf { count -> count.deletions })
        }
        result.add(ThreadFeedRow.WorkGroup(
            "work-toggle:$id", id, visible, summary, expanded, live,
            visible.lastOrNull { it.kind.isToolLike }?.outcome == ThreadFeedActivityOutcome.FAILURE,
            thought, lineCounts,
            threadWorkGlyph(visible), finished?.parts.orEmpty(),
        ))
        if (expanded) {
            visible.forEach { activity ->
                result.add(
                    ThreadFeedRow.WorkRow(
                        "work-row:${activity.id}", activity, live = live && activity == visible.last(),
                        expanded = activity.id in disclosure.rows,
                    ),
                )
            }
        }
    }
}
