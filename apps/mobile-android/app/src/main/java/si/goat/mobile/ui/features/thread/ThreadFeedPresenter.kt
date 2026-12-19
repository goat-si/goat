package si.goat.mobile.ui.features.thread

import si.goat.mobile.core.*

/** RN `apps/mobile/src/lib/threadActivity.ts:1121-1773`, `threadLiveFold.ts:8-74`. */
object ThreadFeedPresenter {
    fun rows(source: ThreadFeedSource, disclosure: ThreadFeedDisclosure): List<ThreadFeedRow> {
        val grouped = groupAdjacentActivities(source.entries)
        val folds = deriveRunFolds(grouped, source.latestRun, source.runlessWorkActive)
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
        val working = source.activeWorkStartedAt != null && source.latestRun?.status != ThreadFeedRunStatus.PREPARING
        val result = mutableListOf<ThreadFeedRow>()
        var workingInserted = false
        var workingReady = activeRun != null && grouped.none { entry ->
            entry is ThreadFeedGroupedEntry.Message && entry.message.runId == activeRun &&
                entry.message.item.kind == ThreadMessageKind.USER
        }
        grouped.forEach { entry ->
            val id = when (entry) {
                is ThreadFeedGroupedEntry.Message -> entry.message.item.id
                is ThreadFeedGroupedEntry.Group -> entry.group.id
            }
            val run = when (entry) {
                is ThreadFeedGroupedEntry.Message -> entry.message.runId
                is ThreadFeedGroupedEntry.Group -> entry.group.runId
            }
            val isPrompt = entry is ThreadFeedGroupedEntry.Message &&
                entry.message.item.kind == ThreadMessageKind.USER
            val matchesRun = run == activeRun && (activeRun != null || source.runlessWorkActive)
            val outside = entry is ThreadFeedGroupedEntry.Group && entry.group.activities.any { activity ->
                activity.isProminent || activity.questionAnswer != null ||
                    activity.kind in setOf(
                        ThreadFeedItemKind.NOTIFICATION, ThreadFeedItemKind.HANDOFF, ThreadFeedItemKind.COMPACTION,
                    ) || activity.subagent?.status?.isActive == true
            }
            if (isPrompt && matchesRun) workingReady = true
            if (working && !workingInserted && matchesRun && workingReady && !isPrompt && !outside) {
                result.add(ThreadFeedRow.Working("working:${activeRun ?: "runless"}", source.activeWorkStartedAt))
                workingInserted = true
            }
            folds[id]?.let { fold ->
                result.add(ThreadFeedRow.RunFold("run-fold:${fold.runId}", fold, fold.runId in disclosure.folds))
            }
            if (id in hidden) return@forEach
            when (entry) {
                is ThreadFeedGroupedEntry.Message -> {
                    val message = entry.message
                    val settled = message.item.kind == ThreadMessageKind.ASSISTANT && !message.item.isStreaming &&
                        (activeRun == null || message.runId != activeRun) && message.item.id in lastReplies.values
                    result.add(ThreadFeedRow.Message("message:${message.item.id}", message, settled))
                }
                is ThreadFeedGroupedEntry.Group -> appendGroup(result, entry.group, disclosure, activeRun, working)
            }
        }
        if (working && !workingInserted) {
            result.add(ThreadFeedRow.Working("working:${activeRun ?: "runless"}", source.activeWorkStartedAt))
        }
        val streaming = (result.lastOrNull() as? ThreadFeedRow.Message)?.message?.item?.isStreaming == true
        val liveActivity = result.any { row ->
            (row is ThreadFeedRow.WorkGroup && row.live) || (row is ThreadFeedRow.WorkRow && row.live)
        }
        if (working && source.latestRun?.turnEnded != true && !streaming && !liveActivity) {
            result.add(ThreadFeedRow.Thinking("live-activity-row", "Thinking"))
        }
        return result
    }

    private fun appendGroup(
        result: MutableList<ThreadFeedRow>,
        group: ThreadFeedActivityGroup,
        disclosure: ThreadFeedDisclosure,
        activeRun: String?,
        working: Boolean,
    ) {
        if (group.activities.firstOrNull()?.kind == ThreadFeedItemKind.SUBAGENT) {
            result.add(ThreadFeedRow.Subagents("subagents:${group.id}", group.activities.mapNotNull { it.subagent }))
            return
        }
        val visible = group.activities.filter { item ->
            item.isProminent || item.lifecycle in setOf(
                ThreadFeedLifecycle.STOPPED, ThreadFeedLifecycle.DECLINED, ThreadFeedLifecycle.IDLE,
            ) ||
                !(item.kind.isToolLike && item.outcome == ThreadFeedActivityOutcome.NEUTRAL) ||
                (working && item.lifecycle == ThreadFeedLifecycle.IN_PROGRESS && item.runId == activeRun)
        }
        if (visible.isEmpty()) return
        val id = "work-group:${group.id}"
        val live = working && visible.any { it.lifecycle == ThreadFeedLifecycle.IN_PROGRESS && it.runId == activeRun }
        if (visible.size == 1 && visible[0].kind != ThreadFeedItemKind.REASONING) {
            result.add(ThreadFeedRow.WorkRow("work-toggle:$id", visible[0], id, live))
            return
        }
        val expanded = id in disclosure.groups
        val summary = if (live) {
            visible.last().liveLabel ?: visible.last().label
        } else {
            summarizeThreadWork(visible).summary
        }
        result.add(ThreadFeedRow.WorkGroup("work-toggle:$id", id, visible, summary, expanded, live))
        if (expanded) {
            visible.forEach { activity ->
                result.add(
                    ThreadFeedRow.WorkRow("work-row:${activity.id}", activity, live = live && activity == visible.last()),
                )
            }
        }
    }
}
