package si.goat.mobile.features.threads.detail

import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.TurnItemRichMetadataStore
import si.goat.mobile.features.threads.SubagentCallPayload
import si.goat.mobile.features.threads.SubagentRunStatus
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.agents.SubagentEntry
import si.goat.mobile.features.threads.agents.SubagentPillSegment
import si.goat.mobile.features.threads.agents.SubagentRoster
import si.goat.mobile.features.threads.agents.SubagentStatus
import si.goat.mobile.features.threads.agents.buildTurnRunsFromChronological
import java.util.Locale

/**
 * Recessed Precision 6 canonical work-log micro-glyphs plus surface/status icons
 * (`apps/mobile/src/features/threads/WorkLogMicroGlyph.tsx` & `thread-work-log-icons.ts`).
 */
enum class WorkLogMicroGlyphKind {
    COMMAND,
    THOUGHT,
    FANOUT,
    FILE,
    DIFF,
    SEARCH,
    BROWSER,
    COMPUTER,
    PHONE,
    ERROR,
}

/**
 * Presented rows for the thread feed in newest-first order (`LazyColumn(reverseLayout = true)`).
 * Mirrors RN `ThreadFeedEntry` (`lib/threadActivity.ts`, `renderFeedEntry.tsx`, and
 * `apps/mobile-ios/Sources/Features/Thread/ThreadWorkLogGrouping.swift`).
 */
sealed interface ThreadFeedPresentationRow {
    val stableKey: String
    val contentType: String

    data class Message(
        val item: ThreadFeedItem,
        val isTerminalAssistantInRun: Boolean = false,
        val showAssistantFooter: Boolean = false,
    ) : ThreadFeedPresentationRow {
        override val stableKey: String = item.compositeKey
        override val contentType: String = "msg:${item.kind.wireName}"
    }

    data class RunFold(
        val foldId: String,
        val runId: String,
        val label: String,
        val expanded: Boolean,
        val hiddenItemCount: Int,
    ) : ThreadFeedPresentationRow {
        override val stableKey: String = "run-fold:$foldId"
        override val contentType: String = "run-fold"
    }

    data class WorkGroupToggle(
        val groupId: String,
        val summary: String,
        val glyph: WorkLogMicroGlyphKind,
        val expanded: Boolean,
        val itemCount: Int,
        val hasFailure: Boolean,
        val additions: Int? = null,
        val deletions: Int? = null,
        val items: List<ThreadFeedItem>,
    ) : ThreadFeedPresentationRow {
        override val stableKey: String = "work-group:$groupId"
        override val contentType: String = "work-group"
    }

    data class WorkActivity(
        val item: ThreadFeedItem,
        val glyph: WorkLogMicroGlyphKind,
        val label: String,
        val failed: Boolean,
        val canExpand: Boolean,
    ) : ThreadFeedPresentationRow {
        override val stableKey: String = "work-row:${item.id}"
        override val contentType: String = "work-row"
    }

    data class SubagentGroup(
        val groupId: String,
        val subagents: List<SubagentCallPayload>,
        val expanded: Boolean,
    ) : ThreadFeedPresentationRow {
        override val stableKey: String = "subagent-group:$groupId"
        override val contentType: String = "subagent-group"
    }
}

private enum class ToolActionBucket {
    COMMAND,
    READ,
    EDIT,
    SEARCH,
    BROWSER,
    PHONE,
    THOUGHT,
    OTHER,
}

private fun classifyToolAction(item: ThreadFeedItem): ToolActionBucket {
    val tool = item.toolCall ?: return ToolActionBucket.OTHER
    if (item.isReasoning || tool.itemType == "reasoning" || tool.toolName.equals("reasoning", ignoreCase = true)) {
        return ToolActionBucket.THOUGHT
    }
    val type = tool.itemType.lowercase(Locale.ROOT)
    val name = tool.toolName.lowercase(Locale.ROOT)
    return when {
        type == "command_execution" || name in setOf("shell", "run_command", "bash", "exec", "command") ->
            ToolActionBucket.COMMAND
        type == "file_change" || name in setOf("edit_file", "write_file", "apply_patch", "patch") ->
            ToolActionBucket.EDIT
        type == "file_search" || type == "web_search" || name.contains("search") || name.contains("grep") || name.contains("find") ->
            ToolActionBucket.SEARCH
        name.contains("read") || name.contains("list") || name.contains("view_file") || name.contains("cat") ->
            ToolActionBucket.READ
        name.contains("phone") || tool.summary.contains("phone.", ignoreCase = true) ->
            ToolActionBucket.PHONE
        name.contains("browser") || tool.summary.contains("tab.", ignoreCase = true) ->
            ToolActionBucket.BROWSER
        else -> ToolActionBucket.OTHER
    }
}

internal fun resolveWorkLogGlyph(item: ThreadFeedItem): WorkLogMicroGlyphKind {
    val tool = item.toolCall ?: return WorkLogMicroGlyphKind.FANOUT
    if (tool.isSevereError || tool.itemType == "error") return WorkLogMicroGlyphKind.ERROR
    return when (classifyToolAction(item)) {
        ToolActionBucket.THOUGHT -> WorkLogMicroGlyphKind.THOUGHT
        ToolActionBucket.COMMAND -> WorkLogMicroGlyphKind.COMMAND
        ToolActionBucket.EDIT -> WorkLogMicroGlyphKind.DIFF
        ToolActionBucket.READ -> WorkLogMicroGlyphKind.FILE
        ToolActionBucket.SEARCH -> WorkLogMicroGlyphKind.SEARCH
        ToolActionBucket.BROWSER -> WorkLogMicroGlyphKind.BROWSER
        ToolActionBucket.PHONE -> WorkLogMicroGlyphKind.PHONE
        ToolActionBucket.OTHER -> if (tool.toolName.contains("screen", ignoreCase = true)) {
            WorkLogMicroGlyphKind.COMPUTER
        } else {
            WorkLogMicroGlyphKind.FANOUT
        }
    }
}

internal const val COMMAND_OUTPUT_STREAM_KIND = "command_output"

/** The host keeps the same tail of a running command's output (`COMMAND_OUTPUT_TAIL_UTF16`, limits.rs:191). */
internal const val LIVE_COMMAND_OUTPUT_MAX_CHARS = 64 * 1024

/** Adds streamed output to the running tool item [itemId]; a settled item keeps its recorded output. */
internal fun ThreadDetailSnapshot.withLiveCommandOutput(itemId: String, text: String, replace: Boolean): ThreadDetailSnapshot {
    val index = items.indexOfFirst { it.id == itemId && it.toolCall?.status == ToolCallStatus.RUNNING }
    if (index < 0) return this
    val item = items[index]
    val call = item.toolCall ?: return this
    val output = tailOfCommandOutput(if (replace) text else call.outputPreview + text)
    if (output == call.outputPreview) return this
    val next = items.toMutableList()
    next[index] = item.copy(toolCall = call.copy(outputPreview = output))
    return copy(items = next)
}

private fun tailOfCommandOutput(output: String): String {
    if (output.length <= LIVE_COMMAND_OUTPUT_MAX_CHARS) return output
    val tail = output.substring(output.length - LIVE_COMMAND_OUTPUT_MAX_CHARS)
    return if (tail.first().isLowSurrogate()) tail.substring(1) else tail
}

/** The host resends `item_started` for every running item on resubscribe; output already shown stays until its replay. */
internal fun keepLiveCommandOutput(existing: List<ThreadFeedItem>, started: ThreadFeedItem): ThreadFeedItem {
    val call = started.toolCall?.takeIf { it.outputPreview.isEmpty() } ?: return started
    val shown = existing.firstOrNull { it.id == started.id }?.toolCall
        ?.takeIf { it.status == ToolCallStatus.RUNNING && it.outputPreview.isNotEmpty() } ?: return started
    return started.copy(toolCall = call.copy(outputPreview = shown.outputPreview))
}

internal fun resolveWorkLogRowLabel(item: ThreadFeedItem, expanded: Boolean): String {
    val tool = item.toolCall ?: return item.body.ifBlank { item.authorLabel }
    if (item.isReasoning || tool.itemType == "reasoning") {
        if (expanded) {
            return if (tool.status == ToolCallStatus.RUNNING) "Thinking" else "Thought"
        }
        return tool.summary.ifBlank {
            LiveGoatCoreClientFeedParser.thoughtLine(tool.outputPreview).ifEmpty { "Thinking" }
        }
    }
    return tool.summary.ifBlank {
        tool.commandOrPath.ifBlank { tool.toolName.ifBlank { item.authorLabel } }
    }
}

internal fun canWorkLogRowExpand(item: ThreadFeedItem): Boolean {
    val tool = item.toolCall ?: return false
    if (tool.isSevereError) return false
    if (tool.itemType == "thread_created") return false
    return tool.commandOrPath.isNotBlank() ||
        tool.outputPreview.isNotBlank() ||
        tool.exitCode != null ||
        item.isReasoning ||
        item.attachments.isNotEmpty() ||
        TurnItemRichMetadataStore.canExpand(item.id)
}

internal fun summarizeToolGroup(items: List<ThreadFeedItem>): Pair<String, WorkLogMicroGlyphKind> {
    val count = items.size
    val buckets = items.map(::classifyToolAction).distinct()
    val single = buckets.singleOrNull()
    return when (single) {
        ToolActionBucket.COMMAND ->
            (if (count == 1) "Ran 1 command" else "Ran $count commands") to WorkLogMicroGlyphKind.COMMAND
        ToolActionBucket.READ ->
            (if (count == 1) "Read 1 file" else "Read $count files") to WorkLogMicroGlyphKind.FILE
        ToolActionBucket.EDIT ->
            (if (count == 1) "Edited 1 file" else "Edited $count files") to WorkLogMicroGlyphKind.DIFF
        ToolActionBucket.SEARCH ->
            (if (count == 1) "Searched 1 query" else "Searched $count queries") to WorkLogMicroGlyphKind.SEARCH
        ToolActionBucket.THOUGHT ->
            (if (count == 1) "Thought" else "Thought ($count steps)") to WorkLogMicroGlyphKind.THOUGHT
        ToolActionBucket.BROWSER ->
            (if (count == 1) "Used browser" else "Used $count browser tools") to WorkLogMicroGlyphKind.BROWSER
        ToolActionBucket.PHONE ->
            (if (count == 1) "Used phone" else "Used $count tools") to WorkLogMicroGlyphKind.PHONE
        ToolActionBucket.OTHER, null ->
            (if (count == 1) "Used 1 tool" else "Used $count tools") to WorkLogMicroGlyphKind.FANOUT
    }
}

/**
 * RN `summarizeSubagentStatuses` (`packages/client-runtime/src/state/subagentDisplay.ts:27-42`).
 */
internal fun summarizeSubagentStatuses(statuses: List<SubagentRunStatus>): String {
    var working = 0
    var done = 0
    var failed = 0
    var stopped = 0
    var idle = 0
    for (status in statuses) {
        when (status) {
            SubagentRunStatus.PENDING, SubagentRunStatus.RUNNING, SubagentRunStatus.WAITING -> working += 1
            SubagentRunStatus.COMPLETED -> done += 1
            SubagentRunStatus.FAILED -> failed += 1
            SubagentRunStatus.IDLE -> idle += 1
            SubagentRunStatus.CANCELLED, SubagentRunStatus.INTERRUPTED -> stopped += 1
        }
    }
    return listOf(
        "working" to working,
        "done" to done,
        "failed" to failed,
        "stopped" to stopped,
        "idle" to idle,
    ).filter { it.second > 0 }.joinToString(" · ") { "${it.second} ${it.first}" }
}

internal fun subagentStatusLabel(status: SubagentRunStatus): String = when (status) {
    SubagentRunStatus.PENDING -> "Pending"
    SubagentRunStatus.RUNNING -> "Working"
    SubagentRunStatus.WAITING -> "Waiting"
    SubagentRunStatus.IDLE -> "Idle"
    SubagentRunStatus.COMPLETED -> "Completed"
    SubagentRunStatus.FAILED -> "Failed"
    SubagentRunStatus.CANCELLED -> "Cancelled"
    SubagentRunStatus.INTERRUPTED -> "Stopped"
}

internal fun subagentGroupElapsedLabel(subagents: List<SubagentCallPayload>): String {
    val starts = subagents.mapNotNull { it.startedAtEpochMs }
    val ends = subagents.mapNotNull { it.completedAtEpochMs }
    if (starts.isNotEmpty() && ends.isNotEmpty() && subagents.none { it.status.isActive }) {
        val delta = ends.max() - starts.min()
        if (delta > 0L) return LiveGoatCoreClientFeedParser.formatWorkLogDurationMs(delta)
    }
    return subagents.firstOrNull { it.durationLabel.isNotBlank() }?.durationLabel.orEmpty()
}

private fun isPureWorkItem(item: ThreadFeedItem): Boolean {
    if (item.approval != null || item.ask != null || item.diff != null) return false
    if (item.kind == ThreadMessageKind.SUBAGENT && item.subagent != null) return true
    if (item.kind == ThreadMessageKind.TOOL && item.toolCall != null) {
        // Standalone tool items with body prose (e.g. legacy fixtures with body text) stay pure work only if body is blank
        // OR if they belong to a run with a subsequent assistant reply.
        return !item.toolCall.isSevereError
    }
    return false
}

private fun isSevereErrorItem(item: ThreadFeedItem): Boolean =
    item.kind == ThreadMessageKind.TOOL && item.toolCall?.isSevereError == true

/**
 * Formats a settled turn fold label (`Worked for 1.1s` / `Worked for 281ms` / `Worked`).
 */
internal fun formatRunFoldLabel(
    runId: String,
    turnItems: List<ThreadFeedItem>,
    boundary: ThreadRunBoundary?,
    startBoundaryMs: Long?,
): String {
    val durationMs: Long? = when {
        boundary?.startedAtEpochMs != null && boundary.finishedAtEpochMs != null &&
            boundary.finishedAtEpochMs > boundary.startedAtEpochMs ->
            boundary.finishedAtEpochMs - boundary.startedAtEpochMs
        else -> {
            val timestamps = turnItems.mapNotNull { it.createdAtEpochMs }
            val start = startBoundaryMs ?: timestamps.minOrNull()
            val end = timestamps.maxOrNull()
            if (start != null && end != null && end > start) end - start else null
        }
    }
    val formatted = durationMs?.let { LiveGoatCoreClientFeedParser.formatWorkLogDurationMs(it) }.orEmpty()
    if (formatted.isNotEmpty()) return "Worked for $formatted"
    val fallbackDur = turnItems.mapNotNull { it.toolCall?.durationLabel?.takeIf(String::isNotBlank) }.firstOrNull()
        ?: turnItems.mapNotNull { it.subagent?.durationLabel?.takeIf(String::isNotBlank) }.firstOrNull()
    return if (!fallbackDur.isNullOrBlank()) "Worked for $fallbackDur" else "Worked"
}

/**
 * Builds the RN-parity presentation row list (returned newest-first for `LazyColumn(reverseLayout = true)`):
 * - Groups consecutive subagent items into a collapsible [ThreadFeedPresentationRow.SubagentGroup].
 * - Groups consecutive tool/reasoning items (>= 2) into a collapsible [ThreadFeedPresentationRow.WorkGroupToggle].
 * - Folds settled turns that have work items behind a [ThreadFeedPresentationRow.RunFold] (`Worked for ...`).
 * - Never hides inline approvals, inline asks, diffs, severe provider errors, or active/streaming runs.
 */
internal fun buildThreadFeedPresentation(
    itemsNewestFirst: List<ThreadFeedItem>,
    runBoundaries: List<ThreadRunBoundary>,
    isStreaming: Boolean,
    expandedRunFoldIds: Set<String>,
    expandedWorkGroupIds: Set<String>,
    expandedSubagentGroupIds: Set<String>,
    expandedToolCallIds: Set<String>,
    groupNames: ThreadWorkGroupNames = ThreadWorkGroupNames(),
): List<ThreadFeedPresentationRow> {
    if (itemsNewestFirst.isEmpty()) return emptyList()
    groupNames.begin()
    val chronological = itemsNewestFirst.asReversed()
    val boundaryByRunId = runBoundaries.associateBy { it.runId }

    // Segment chronological items into turns anchored by USER messages or explicit runIds.
    data class TurnSlice(
        val foldKey: String,
        val runId: String?,
        val userStartMs: Long?,
        val items: MutableList<ThreadFeedItem> = mutableListOf(),
    )

    val outChronological = ArrayList<ThreadFeedPresentationRow>(chronological.size)
    val slices = ArrayList<TurnSlice>()
    var currentSlice: TurnSlice? = null
    var lastUserMs: Long? = null
    var runlessSeq = 0
    val runSegmentCounts = HashMap<String, Int>()

    for (item in chronological) {
        if (item.kind == ThreadMessageKind.USER) {
            currentSlice = null
            lastUserMs = item.createdAtEpochMs
            slices.add(
                TurnSlice(
                    foldKey = "user:${item.id}",
                    runId = null,
                    userStartMs = null,
                ).also { it.items.add(item) },
            )
            continue
        }
        val itemRunId = item.runId
        val active = currentSlice
        // Break on null->non-null runId transition OR distinct runIds (prevents absorbing named runs into runless prefix).
        val shouldStartNewSlice = active == null ||
            (itemRunId != null && active.runId != itemRunId)
        if (shouldStartNewSlice) {
            val foldKey = if (itemRunId != null) {
                val segIndex = runSegmentCounts[itemRunId] ?: 0
                runSegmentCounts[itemRunId] = segIndex + 1
                if (segIndex == 0) itemRunId else "$itemRunId:seg-$segIndex"
            } else {
                "turn-${++runlessSeq}-${item.id}"
            }
            val next = TurnSlice(
                foldKey = foldKey,
                runId = itemRunId,
                userStartMs = lastUserMs,
            )
            next.items.add(item)
            slices.add(next)
            currentSlice = next
            lastUserMs = null
        } else {
            active!!.items.add(item)
        }
    }

    val latestSliceIndex = slices.indexOfLast { it.items.none { item -> item.kind == ThreadMessageKind.USER } }

    for ((sliceIdx, slice) in slices.withIndex()) {
        if (slice.items.size == 1 && slice.items[0].kind == ThreadMessageKind.USER) {
            outChronological.add(ThreadFeedPresentationRow.Message(item = slice.items[0]))
            continue
        }
        val items = slice.items
        val hasStreamingItem = items.any { it.isStreaming }
        val hasLiveWork = items.any {
            it.toolCall?.status == ToolCallStatus.RUNNING || it.subagent?.status?.isActive == true
        }
        val hasSevereError = items.any(::isSevereErrorItem)
        val isActiveTurn = (isStreaming && sliceIdx == latestSliceIndex) || hasStreamingItem || hasLiveWork

        val terminalAssistantId = items.lastOrNull {
            it.kind == ThreadMessageKind.ASSISTANT &&
                it.approval == null &&
                it.ask == null &&
                it.diff == null &&
                it.toolCall == null &&
                it.subagent == null
        }?.id

        val foldableWorkItems = items.filter { item ->
            item.id != terminalAssistantId &&
                isPureWorkItem(item) &&
                item.subagent?.status?.isActive != true
        }
        // Only fold a settled turn that has foldable work AND (a terminal assistant reply or finished boundary).
        val boundary = slice.runId?.let { boundaryByRunId[it] }
        val isSettledWithWork = !isActiveTurn &&
            !hasSevereError &&
            foldableWorkItems.isNotEmpty() &&
            (terminalAssistantId != null || boundary?.finishedAtEpochMs != null)

        val foldId = slice.foldKey
        val foldExpanded = foldId in expandedRunFoldIds
        val hiddenIds = if (isSettledWithWork) foldableWorkItems.mapTo(HashSet()) { it.id } else emptySet()

        var emittedFold = false
        var idx = 0
        while (idx < items.size) {
            val item = items[idx]
            val isHiddenByFold = item.id in hiddenIds

            if (isSettledWithWork && isHiddenByFold && !emittedFold) {
                emittedFold = true
                outChronological.add(
                    ThreadFeedPresentationRow.RunFold(
                        foldId = foldId,
                        runId = slice.runId ?: foldId,
                        label = formatRunFoldLabel(
                            runId = slice.runId ?: foldId,
                            turnItems = items,
                            boundary = boundary,
                            startBoundaryMs = slice.userStartMs,
                        ),
                        expanded = foldExpanded,
                        hiddenItemCount = hiddenIds.size,
                    ),
                )
            }

            if (isHiddenByFold && !foldExpanded) {
                idx += 1
                continue
            }

            // Consecutive subagents group together.
            if (item.kind == ThreadMessageKind.SUBAGENT && item.subagent != null) {
                val subagents = ArrayList<SubagentCallPayload>()
                val callIds = ArrayList<String>()
                while (idx < items.size && items[idx].kind == ThreadMessageKind.SUBAGENT && items[idx].subagent != null) {
                    val cur = items[idx]
                    if (isSettledWithWork && cur.id in hiddenIds && !foldExpanded) break
                    subagents.add(cur.subagent!!)
                    callIds.add(cur.id)
                    idx += 1
                }
                val groupId = "sub:" + groupNames.nameOf(callIds)
                outChronological.add(
                    ThreadFeedPresentationRow.SubagentGroup(
                        groupId = groupId,
                        subagents = subagents,
                        expanded = groupId in expandedSubagentGroupIds,
                    ),
                )
                continue
            }

            // Severe error row renders directly as a work activity error row.
            if (isSevereErrorItem(item)) {
                outChronological.add(
                    ThreadFeedPresentationRow.WorkActivity(
                        item = item,
                        glyph = WorkLogMicroGlyphKind.ERROR,
                        label = resolveWorkLogRowLabel(item, expanded = false),
                        failed = true,
                        canExpand = false,
                    ),
                )
                idx += 1
                continue
            }

            // Consecutive non-reasoning pure tool items (>= 2) group into a collapsible tools toggle;
            // reasoning items stay standalone THOUGHT rows matching RN threadActivity.ts:1660-1755.
            val isReasoningItem = item.isReasoning || item.toolCall?.itemType == "reasoning"
            if (item.kind == ThreadMessageKind.TOOL && item.toolCall != null &&
                !isReasoningItem &&
                item.approval == null && item.ask == null && item.diff == null
            ) {
                val runTools = ArrayList<ThreadFeedItem>()
                while (idx < items.size) {
                    val cur = items[idx]
                    val curIsReasoning = cur.isReasoning || cur.toolCall?.itemType == "reasoning"
                    val curIsPureTool = cur.kind == ThreadMessageKind.TOOL &&
                        cur.toolCall != null &&
                        !curIsReasoning &&
                        !cur.toolCall.isSevereError &&
                        cur.approval == null &&
                        cur.ask == null &&
                        cur.diff == null
                    if (!curIsPureTool) break
                    if (isSettledWithWork && cur.id in hiddenIds && !foldExpanded) break
                    runTools.add(cur)
                    idx += 1
                }
                if (runTools.size >= 2) {
                    val groupId = "tools:" + groupNames.nameOf(runTools.map { it.id })
                    val (summary, glyph) = summarizeToolGroup(runTools)
                    val totalAdd = runTools.mapNotNull { it.toolCall?.additions }.takeIf { it.isNotEmpty() }?.sum()
                    val totalDel = runTools.mapNotNull { it.toolCall?.deletions }.takeIf { it.isNotEmpty() }?.sum()
                    outChronological.add(
                        ThreadFeedPresentationRow.WorkGroupToggle(
                            groupId = groupId,
                            summary = summary,
                            glyph = glyph,
                            expanded = groupId in expandedWorkGroupIds,
                            itemCount = runTools.size,
                            hasFailure = runTools.any { it.toolCall?.status == ToolCallStatus.FAILED },
                            additions = totalAdd,
                            deletions = totalDel,
                            items = runTools,
                        ),
                    )
                } else {
                    val single = runTools.single()
                    val expanded = single.id in expandedToolCallIds
                    outChronological.add(
                        ThreadFeedPresentationRow.WorkActivity(
                            item = single,
                            glyph = resolveWorkLogGlyph(single),
                            label = resolveWorkLogRowLabel(single, expanded = expanded),
                            failed = single.toolCall?.status == ToolCallStatus.FAILED,
                            canExpand = canWorkLogRowExpand(single),
                        ),
                    )
                }
                continue
            }

            if (item.kind == ThreadMessageKind.TOOL && item.toolCall != null &&
                isReasoningItem &&
                item.approval == null && item.ask == null && item.diff == null
            ) {
                val expanded = item.id in expandedToolCallIds
                outChronological.add(
                    ThreadFeedPresentationRow.WorkActivity(
                        item = item,
                        glyph = WorkLogMicroGlyphKind.THOUGHT,
                        label = resolveWorkLogRowLabel(item, expanded = expanded),
                        failed = item.toolCall.status == ToolCallStatus.FAILED,
                        canExpand = canWorkLogRowExpand(item),
                    ),
                )
                idx += 1
                continue
            }

            val isTerminal = item.id == terminalAssistantId
            val showFooter = isTerminal && !isActiveTurn && !item.isStreaming && item.body.isNotBlank()
            outChronological.add(
                ThreadFeedPresentationRow.Message(
                    item = item,
                    isTerminalAssistantInRun = isTerminal,
                    showAssistantFooter = showFooter,
                ),
            )
            idx += 1
        }
    }

    return outChronological.asReversed()
}

/**
 * Derives the floating [SubagentPillSegment] (`2 done` / `1/2` working) strictly following RN
 * `deriveThreadTurnSubagents` + `resolveSubagentPillSegment`
 * (`packages/client-runtime/src/state/threadSubagents.ts:39-117`, `floating-working-control.tsx`).
 */
internal fun deriveThreadSubagentPill(
    itemsNewestFirst: List<ThreadFeedItem>,
    runBoundaries: List<ThreadRunBoundary> = emptyList(),
    isStreaming: Boolean = false,
): SubagentPillSegment? {
    if (itemsNewestFirst.isEmpty()) return null
    val chronological = itemsNewestFirst.asReversed()
    val byId = LinkedHashMap<String, SubagentEntry>()

    for (item in chronological) {
        val rid = item.runId?.trim()?.takeIf { it.isNotEmpty() }
        val payload = item.subagent ?: continue
        val prev = byId[payload.subagentId]
        val ts = payload.completedAtEpochMs ?: payload.startedAtEpochMs ?: item.createdAtEpochMs ?: 0L
        val started = listOfNotNull(prev?.startedAtMs, payload.startedAtEpochMs ?: item.createdAtEpochMs)
            .filter { it > 0L }
            .minOrNull()
        val mappedStatus = when (payload.status) {
            SubagentRunStatus.PENDING -> SubagentStatus.PENDING
            SubagentRunStatus.RUNNING -> SubagentStatus.RUNNING
            SubagentRunStatus.WAITING -> SubagentStatus.WAITING
            SubagentRunStatus.IDLE -> SubagentStatus.IDLE
            SubagentRunStatus.COMPLETED -> SubagentStatus.COMPLETED
            SubagentRunStatus.FAILED -> SubagentStatus.FAILED
            SubagentRunStatus.CANCELLED -> SubagentStatus.CANCELLED
            SubagentRunStatus.INTERRUPTED -> SubagentStatus.INTERRUPTED
        }
        byId[payload.subagentId] = SubagentEntry(
            id = payload.subagentId,
            label = payload.title.ifBlank { prev?.label.orEmpty() },
            runId = rid ?: prev?.runId,
            status = mappedStatus,
            startedAtMs = started,
            updatedAtMs = maxOf(prev?.updatedAtMs ?: 0L, ts),
            workflow = payload.workflow ?: prev?.workflow,
            childThreadId = payload.childThreadId ?: prev?.childThreadId,
            completedAtMs = payload.completedAtEpochMs ?: prev?.completedAtMs,
        )
    }
    if (byId.isEmpty()) return null

    val runs = buildTurnRunsFromChronological(
        runBoundaries = runBoundaries,
        chronologicalItems = chronological,
        isStreaming = isStreaming,
    )
    return SubagentRoster.pillSegment(SubagentRoster.derive(runs, byId.values.toList()))
}

/**
 * Keeps the name a group of tool calls was first shown with. A group is named after its first call, and an older page can bring earlier calls of
 * it. Under a new name its row would count as another one, and a group the person opened would close.
 */
internal class ThreadWorkGroupNames {
    private val nameByCall = HashMap<String, String>()
    private val taken = HashSet<String>()

    /** Before the groups of a feed are named, from top to bottom. */
    fun begin() = taken.clear()

    /** Two groups never share a name, also after one was split. */
    fun nameOf(calls: List<String>): String {
        val known = calls.firstNotNullOfOrNull { call -> nameByCall[call]?.takeIf { it !in taken } }
        val name = known ?: calls.firstOrNull { it !in taken } ?: (calls.first() + ":" + taken.size)
        taken += name
        calls.forEach { nameByCall[it] = name }
        return name
    }
}
