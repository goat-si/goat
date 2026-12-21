package si.goat.mobile.core.rpc

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.settings.diagnostics.SettingsThreadStreamDiagnosticsRegistry
import si.goat.mobile.features.threads.LiveThreadModels
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ToolCallStatus
import java.util.Collections
import java.util.concurrent.ConcurrentHashMap

/**
 * Owns thread stream state, single-writer `P0-08` raw `text_append` buffers, `thread_reset`,
 * `thread_caught_up`, `item_started`, `thread_event`/`thread_event_batch` projection, and run
 * boundary merging for [LiveGoatCoreClientFrames].
 */
internal class LiveGoatCoreClientThreadFrames(
    private val threadFlows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    private val streamingDeltaFlows: ConcurrentHashMap<String, MutableStateFlow<String>>,
    private val latestSeqByThread: ConcurrentHashMap<String, Long>,
    private val threadModels: LiveThreadModels,
    private val defaultThreadSnapshot: (String) -> ThreadDetailSnapshot,
    private val isConnected: (String) -> Boolean,
    private val onThreadReset: (String) -> Unit,
    private val onThreadCursorUpdatedProvider: () -> ((String, String, String) -> Unit)?,
    private val recordThreadRequestTarget: (String, String, String) -> Unit,
    private val recordAskQuestionId: (String, String) -> Unit,
    private val recordAttachmentThread: (String, String, String) -> Unit,
    private val updateCardFromThreadEvents: (String, String, Boolean?, String?, Long) -> Unit,
    private val clockMs: () -> Long,
) {
    private val threadCursorByScopedId = ConcurrentHashMap<String, String>()
    private val liveCoveredInputIdsByThread = ConcurrentHashMap<String, MutableSet<String>>()
    private val liveSuppressedInputIdsByThread = ConcurrentHashMap<String, MutableSet<String>>()
    private val liveInputHumanByThread = ConcurrentHashMap<String, ConcurrentHashMap<String, Boolean>>()
    private val liveReadAtMsByThread = ConcurrentHashMap<String, ConcurrentHashMap<String, Long>>()
    private val nonAssistantStreamItems = ConcurrentHashMap.newKeySet<String>()
    private val rawTextAppendDrivenItems = ConcurrentHashMap.newKeySet<String>()
    private val rawTextAppendBufferByScopedId = ConcurrentHashMap<String, String>()
    private val streamScopeByTransportThread = ConcurrentHashMap<String, String>()

    fun isNonAssistantStreamItem(environmentId: String, threadId: String, itemId: String): Boolean {
        if (itemId.isBlank()) return false
        val resolvedEnv = resolveStreamScopeEnv(environmentId, threadId)
        val scoped = HostScopedThreadId.format(resolvedEnv, threadId)
        return nonAssistantStreamItems.contains("$scoped::$itemId") ||
            nonAssistantStreamItems.contains("$environmentId::$threadId::$itemId")
    }

    fun isRawTextAppendDriven(environmentId: String, threadId: String, itemId: String): Boolean {
        val resolvedEnv = resolveStreamScopeEnv(environmentId, threadId)
        val scoped = HostScopedThreadId.format(resolvedEnv, threadId)
        if (itemId.isNotBlank()) {
            if (rawTextAppendDrivenItems.contains("$scoped::$itemId") ||
                rawTextAppendDrivenItems.contains("$environmentId::$threadId::$itemId")
            ) {
                return true
            }
        }
        return rawTextAppendDrivenItems.contains("$scoped::*") ||
            rawTextAppendDrivenItems.contains("$environmentId::$threadId::*")
    }

    fun clearRawStreamBuffer(scopedThreadId: String) {
        rawTextAppendBufferByScopedId.remove(scopedThreadId)
        val rawTid = HostScopedThreadId.parse(scopedThreadId).threadId
        rawTextAppendDrivenItems.removeAll { key ->
            key.startsWith("$scopedThreadId::") || (rawTid.isNotEmpty() && key.contains("::$rawTid::"))
        }
    }

    fun resolveStreamScopeEnv(transportEnvId: String, rawThreadId: String): String =
        streamScopeByTransportThread["$transportEnvId::$rawThreadId"] ?: transportEnvId

    fun threadCursorFor(scopedThreadId: String): String? = threadCursorByScopedId[scopedThreadId]

    fun evictThread(scopedId: String) {
        threadCursorByScopedId.remove(scopedId)
        threadModels.remove(scopedId)
        liveCoveredInputIdsByThread.remove(scopedId)
        liveSuppressedInputIdsByThread.remove(scopedId)
        liveInputHumanByThread.remove(scopedId)
        liveReadAtMsByThread.remove(scopedId)
        nonAssistantStreamItems.removeAll { it.startsWith("$scopedId::") }
        clearRawStreamBuffer(scopedId)
    }

    fun clearEnvironment(environmentId: String) {
        threadCursorByScopedId.keys.removeAll { key ->
            HostScopedThreadId.parse(key, environmentId).environmentId == environmentId
        }
        liveReadAtMsByThread.keys.removeAll { key ->
            HostScopedThreadId.parse(key, environmentId).environmentId == environmentId
        }
    }

    fun handleThreadReset(environmentId: String, root: JSONObject) {
        val rawThreadId = root.optNullableString("threadId")?.trim().orEmpty()
        if (rawThreadId.isEmpty()) return
        val scopedId = HostScopedThreadId.format(environmentId, rawThreadId)
        latestSeqByThread.remove(scopedId)
        evictThread(scopedId)
        onThreadReset(scopedId)
        threadFlows[scopedId]?.update { current ->
            (current ?: defaultThreadSnapshot(scopedId)).copy(
                items = emptyList(),
                runBoundaries = emptyList(),
                pendingResends = emptyList(),
                pendingApprovals = emptyList(),
                pendingUserInputs = emptyList(),
                hasLoadedHistory = false,
                loadError = null,
            )
        }
        SettingsThreadStreamDiagnosticsRegistry.recordStreamEvent(
            environmentId = environmentId,
            threadId = scopedId,
            eventKind = "reset",
            isStreaming = false,
            nowMs = clockMs(),
        )
    }

    fun handleThreadCaughtUp(
        environmentId: String,
        rawJson: String,
        root: JSONObject,
        canonicalScopeEnv: String? = null,
    ) {
        val projectedRoot = MobileWireFfi.projectThreadCaughtUpJson(rawJson)
            ?.let { runCatching { JSONObject(it) }.getOrNull() }
        val rawThreadId = projectedRoot?.optNonNullString("threadId")?.trim().orEmpty()
            .ifEmpty { root.optNonNullString("threadId").trim() }
        if (rawThreadId.isEmpty()) return
        val machineNodeId = canonicalScopeEnv?.trim()?.takeIf { it.isNotEmpty() }
            ?: projectedRoot?.optJSONObject("machine")?.optNonNullString("nodeId")?.trim()?.takeIf { it.isNotEmpty() }
            ?: resolveFrameScopeEnv(environmentId, root)
        val scopedId = HostScopedThreadId.format(machineNodeId, rawThreadId)
        val cursorJson = root.optJSONObject("cursor")?.toString() ?: projectedRoot?.let { proj ->
            val epoch = proj.optNonNullString("cursorEpoch").ifEmpty { proj.optNonNullString("cursor_epoch") }
            val seq = proj.optLong("cursorSeq", proj.optLong("cursor_seq", -1L))
            if (epoch.isNotEmpty() || seq >= 0L) {
                JSONObject().put("epoch", epoch).put("seq", seq.coerceAtLeast(0L)).toString()
            } else {
                null
            }
        }
        if (!cursorJson.isNullOrBlank()) {
            threadCursorByScopedId[scopedId] = cursorJson
            onThreadCursorUpdatedProvider()?.invoke(environmentId, scopedId, cursorJson)
        }
        val fold = root.optJSONObject("fold")
        var caughtUpStreaming: Boolean? = null
        if (fold != null) {
            val activeRunId = if (fold.isNull("activeRunId")) "" else fold.optString("activeRunId", "").trim()
            val shouldStream = activeRunId.isNotEmpty()
            caughtUpStreaming = shouldStream
            val foldProj = si.goat.mobile.features.threads.detail.ThreadHeldInputsParser.parseFold(fold)
            val serverQueueState = si.goat.mobile.features.threads.ServerQueueAndHoldStore.recordFold(scopedId, fold)
            threadFlows[scopedId]?.update { current ->
                if (current == null) {
                    null
                } else {
                    val nextApprovals = foldProj.pendingApprovals
                    val nextInputs = foldProj.pendingUserInputs
                    val localOnly = current.outbox.filterNot {
                        si.goat.mobile.features.threads.detail.ThreadControlCoordinator.isServerQueuedInputId(it.id)
                    }
                    val mergedOutbox = si.goat.mobile.features.threads.ServerQueueAndHoldStore.mergeOutbox(
                        serverQueueState.queuedInputs,
                        localOnly,
                    )
                    if (current.isStreaming == shouldStream &&
                        current.pendingResends == foldProj.pendingResends &&
                        current.pendingApprovals == nextApprovals &&
                        current.pendingUserInputs == nextInputs &&
                        current.outbox == mergedOutbox
                    ) {
                        current
                    } else {
                        current.copy(
                            isStreaming = shouldStream,
                            pendingResends = foldProj.pendingResends,
                            pendingApprovals = nextApprovals,
                            pendingUserInputs = nextInputs,
                            outbox = mergedOutbox,
                        )
                    }
                }
            }
        }
        val caughtUpSeq = root.optJSONObject("cursor")?.optLong("seq", -1L)?.takeIf { it >= 0L }
            ?: projectedRoot?.optLong("cursorSeq", projectedRoot.optLong("cursor_seq", -1L))?.takeIf { it >= 0L }
        SettingsThreadStreamDiagnosticsRegistry.recordStreamEvent(
            environmentId = machineNodeId,
            threadId = scopedId,
            eventKind = "caught_up",
            isStreaming = caughtUpStreaming,
            seq = caughtUpSeq,
            nowMs = clockMs(),
        )
    }

    fun handleItemStarted(transportEnvId: String, root: JSONObject) {
        val rawThreadId = root.optNonNullString("threadId").trim()
        val itemObj = root.optJSONObject("item") ?: return
        if (rawThreadId.isEmpty()) return
        val scopedEnv = resolveFrameScopeEnv(transportEnvId, root)
        val scopedId = HostScopedThreadId.format(scopedEnv, rawThreadId)
        val runId = root.optNonNullString("runId").trim().ifEmpty { itemObj.optNonNullString("runId").trim().ifEmpty { null } }
        val tsMs = LiveGoatCoreClientFeedParser.extractTimestampMs(itemObj) ?: clockMs()
        val startedObj = JSONObject(itemObj.toString()).apply {
            if (!has("status") || isNull("status")) put("status", "running")
        }
        val parsed = LiveGoatCoreClientItemParser.parseCompletedTurnItem(
            item = startedObj,
            seq = 0L,
            index = 0,
            timestampLabel = "now",
            runId = runId,
            tsMs = tsMs,
            hostRequestIdByItemId = emptyMap(),
            runStartMsById = emptyMap(),
        ) ?: return
        val runningItem = parsed.copy(
            isStreaming = parsed.kind == ThreadMessageKind.ASSISTANT,
            toolCall = parsed.toolCall?.copy(status = ToolCallStatus.RUNNING),
        )
        val flow = threadFlows.getOrPut(scopedId) { MutableStateFlow(defaultThreadSnapshot(scopedId)) }
        flow.update { current ->
            val base = current ?: defaultThreadSnapshot(scopedId)
            val merged = LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(
                existingNewestFirst = base.items,
                incomingChronological = listOf(runningItem),
                evictStreamingPlaceholders = false,
            )
            base.copy(
                items = merged,
                isStreaming = true,
                isOffline = !isConnected(transportEnvId),
                hasLoadedHistory = true,
                loadError = null,
            )
        }
        SettingsThreadStreamDiagnosticsRegistry.recordStreamEvent(
            environmentId = scopedEnv,
            threadId = scopedId,
            eventKind = "item_started",
            isStreaming = true,
            nowMs = tsMs,
        )
    }

    fun handleTextAppend(transportEnvId: String, root: JSONObject) {
        val rawThreadId = root.optNonNullString("threadId").trim()
        if (rawThreadId.isEmpty()) return
        val scopedEnv = resolveFrameScopeEnv(transportEnvId, root)
        val scopedId = HostScopedThreadId.format(scopedEnv, rawThreadId)
        streamScopeByTransportThread["$transportEnvId::$rawThreadId"] = scopedEnv
        val itemId = root.optNonNullString("itemId").trim()
        val streamKind = root.optNonNullString("streamKind").trim().ifEmpty { null }
        val isAssistantStream = MobileWireFfi.isAssistantMarkdownStream(streamKind)
        if (!isAssistantStream) {
            if (itemId.isNotEmpty()) {
                nonAssistantStreamItems.add("$scopedId::$itemId")
                nonAssistantStreamItems.add("$transportEnvId::$rawThreadId::$itemId")
                rawTextAppendDrivenItems.add("$scopedId::$itemId")
                rawTextAppendDrivenItems.add("$transportEnvId::$rawThreadId::$itemId")
            }
            val authoritative = rawTextAppendBufferByScopedId[scopedId].orEmpty()
            streamingDeltaFlows[scopedId]?.let { if (it.value != authoritative) it.value = authoritative }
            SettingsThreadStreamDiagnosticsRegistry.recordStreamEvent(
                environmentId = scopedEnv,
                threadId = scopedId,
                eventKind = "delta_non_assistant",
                deltaChars = root.optNonNullString("text").length,
                isStreaming = true,
                nowMs = clockMs(),
            )
            return
        }
        if (itemId.isNotEmpty()) {
            nonAssistantStreamItems.remove("$scopedId::$itemId")
            nonAssistantStreamItems.remove("$transportEnvId::$rawThreadId::$itemId")
            rawTextAppendDrivenItems.add("$scopedId::$itemId")
            rawTextAppendDrivenItems.add("$transportEnvId::$rawThreadId::$itemId")
        }
        rawTextAppendDrivenItems.add("$scopedId::*")
        rawTextAppendDrivenItems.add("$transportEnvId::$rawThreadId::*")
        val text = root.optNonNullString("text")
        val replace = root.optBoolean("replace", false)
        // Maintain the single authoritative stream buffer for raw `text_append` frames (`P0-08`),
        // overwriting `deltaFlow` directly so an async Rust `VISIBLE_THREAD_DELTA` race can never double tokens.
        val nextText = rawTextAppendBufferByScopedId.compute(scopedId) { _, prev ->
            if (replace) text else (prev ?: "") + text
        }.orEmpty()
        val deltaFlow = streamingDeltaFlows.getOrPut(scopedId) { MutableStateFlow("") }
        deltaFlow.value = nextText
        threadFlows[scopedId]?.update { current ->
            if (current == null || current.isStreaming) current else current.copy(isStreaming = true)
        }
        SettingsThreadStreamDiagnosticsRegistry.recordStreamEvent(
            environmentId = scopedEnv,
            threadId = scopedId,
            eventKind = if (replace) "delta_replace" else "delta",
            deltaChars = text.length,
            isStreaming = true,
            nowMs = clockMs(),
        )
    }

    fun applyThreadLines(
        environmentId: String,
        rawThreadId: String,
        lines: List<JSONObject>,
        replace: Boolean,
        transportEnvId: String = environmentId,
    ) {
        val scopedId = HostScopedThreadId.format(environmentId, rawThreadId)
        val flow = threadFlows.getOrPut(scopedId) { MutableStateFlow(defaultThreadSnapshot(scopedId)) }
        var maxSeq = latestSeqByThread[scopedId] ?: 0L
        val hostRequestIdByItemId = LinkedHashMap<String, String>()
        val runStartMsById = LinkedHashMap<String, Long>()
        val runFinishMsById = LinkedHashMap<String, Long>()
        val coveredInputIds = liveCoveredInputIdsByThread.computeIfAbsent(scopedId) {
            Collections.newSetFromMap(ConcurrentHashMap())
        }
        val suppressedInputIds = liveSuppressedInputIdsByThread.computeIfAbsent(scopedId) {
            Collections.newSetFromMap(ConcurrentHashMap())
        }
        val inputHumanMap = liveInputHumanByThread.computeIfAbsent(scopedId) { ConcurrentHashMap() }
        val readAtMsByInputId = liveReadAtMsByThread.computeIfAbsent(scopedId) { ConcurrentHashMap() }
        if (replace) readAtMsByInputId.clear()
        val newlySuppressedIds = HashSet<String>()
        var sawNewReadAt = false
        var sawAnonymousRunFinish = false
        var sawNewUserTurn = false
        var latestAssistantExcerpt: String? = null
        var latestEventTsMs: Long? = null

        fun lineInputId(line: JSONObject): String =
            line.optNonNullString("inputId").trim().ifEmpty { line.optNonNullString("id").trim() }

        fun suppressInput(line: JSONObject) {
            val id = lineInputId(line)
            if (id.isNotEmpty()) {
                suppressedInputIds.add(id)
                newlySuppressedIds.add(id)
            }
        }

        for (line in lines) {
            val tag = line.optNonNullString("type").lowercase()
            val tsMs = LiveGoatCoreClientFeedParser.extractTimestampMs(line)
            if (tsMs != null && (latestEventTsMs == null || tsMs > latestEventTsMs)) latestEventTsMs = tsMs
            when (tag) {
                "input.accepted" -> lineInputId(line).takeIf { it.isNotEmpty() }?.let {
                    inputHumanMap[it] = LiveGoatCoreClientItemParser.isHumanInputAccepted(line)
                }
                "input.cancelled", "input.dropped" -> suppressInput(line)
                "input.changed" -> if (line.optBoolean("cancelled", false)) suppressInput(line)
                "input.delivered" -> {
                    val outcome = line.optNonNullString("outcome")
                    if (outcome.equals("refused", ignoreCase = true)) {
                        suppressInput(line)
                    } else if (outcome.equals("accepted", ignoreCase = true)) {
                        val iid = lineInputId(line)
                        val at = tsMs ?: clockMs()
                        if (iid.isNotEmpty() && at > 0L && readAtMsByInputId.putIfAbsent(iid, at) == null) sawNewReadAt = true
                    }
                }
                "input.steer_read" -> {
                    val iid = lineInputId(line)
                    val at = tsMs ?: clockMs()
                    if (iid.isNotEmpty() && at > 0L && readAtMsByInputId.putIfAbsent(iid, at) == null) sawNewReadAt = true
                }
                "item.completed" -> {
                    val nested = line.optJSONObject("item")
                    if (nested != null && nested.optNonNullString("type").equals("user_message", ignoreCase = true)) {
                        nested.optNonNullString("messageId").trim().takeIf { it.isNotEmpty() }?.let { coveredInputIds.add(it) }
                        nested.optNonNullString("id").trim().takeIf { it.isNotEmpty() }?.let { coveredInputIds.add(it) }
                    }
                }
                "request.opened" -> {
                    val reqId = line.optNonNullString("requestId").trim()
                    val itemId = line.optNonNullString("itemId").trim()
                    if (reqId.isNotEmpty() && itemId.isNotEmpty()) hostRequestIdByItemId[itemId] = reqId
                }
                "run.started" -> {
                    val rid = line.optNonNullString("runId").trim()
                    val startedMs = tsMs ?: clockMs()
                    if (rid.isNotEmpty() && !runStartMsById.containsKey(rid)) runStartMsById[rid] = startedMs
                    val inputIds = line.optJSONArray("inputIds")
                    if (inputIds != null && startedMs > 0L) {
                        for (k in 0 until inputIds.length()) {
                            val iid = inputIds.optString(k, "").trim()
                            if (iid.isNotEmpty() && readAtMsByInputId.putIfAbsent(iid, startedMs) == null) sawNewReadAt = true
                        }
                    }
                }
                "run.finished" -> {
                    val rid = line.optNonNullString("runId").trim()
                    if (rid.isNotEmpty()) runFinishMsById[rid] = tsMs ?: clockMs() else sawAnonymousRunFinish = true
                }
            }
        }
        val parsedItems = ArrayList<ThreadFeedItem>()
        val resolutionObjects = ArrayList<JSONObject>()
        for ((index, line) in lines.withIndex()) {
            val seq = line.optLong("seq", 0L)
            val lineTag = line.optNonNullString("type").lowercase()
            if (seq > maxSeq) {
                threadModels.line(scopedId, line)
                maxSeq = seq
            } else if (si.goat.mobile.features.threads.ServerQueueAndHoldStore.isQueueLifecycleTag(lineTag)) {
                // `card_changed` advances `latestSeqByThread` to `card.appliedSeq` even though cards
                // omit `queuedInputs`; always apply queue/hold lines via ServerQueueAndHoldStore's own seq guard.
                if (si.goat.mobile.features.threads.ServerQueueAndHoldStore.applyLiveLine(scopedId, line)) {
                    val serverQueued = si.goat.mobile.features.threads.ServerQueueAndHoldStore.serverQueuedFor(scopedId)
                    threadFlows[scopedId]?.update { cur ->
                        if (cur == null) null else {
                            val localOnly = cur.outbox.filterNot {
                                si.goat.mobile.features.threads.detail.ThreadControlCoordinator.isServerQueuedInputId(it.id)
                            }
                            cur.copy(outbox = si.goat.mobile.features.threads.ServerQueueAndHoldStore.mergeOutbox(serverQueued, localOnly))
                        }
                    }
                }
            }
            if (lineTag == "input.accepted") {
                val inputId = lineInputId(line)
                if (inputId.isNotEmpty() && (inputId in coveredInputIds || inputId in suppressedInputIds)) continue
            }
            if (lineTag == "request.resolved") {
                resolutionObjects.add(line)
                continue
            }
            LiveGoatCoreClientProjections.parseLogLine(
                line, index, hostRequestIdByItemId, runStartMsById, inputHumanMap, readAtMsByInputId,
            )?.let { item ->
                if (item.kind == ThreadMessageKind.ASSISTANT &&
                    !item.isStreaming &&
                    item.stallNotice == null &&
                    item.attachments.isEmpty() &&
                    item.artifacts.isEmpty() &&
                    item.toolCall == null &&
                    item.subagent == null &&
                    item.diff == null &&
                    item.approval == null &&
                    item.ask == null &&
                    MobileWireFfi.isNoReplySuppressed(item.body)
                ) {
                    return@let
                }
                item.approval?.approvalId?.let { recordThreadRequestTarget(it, environmentId, rawThreadId) }
                item.ask?.let { ask ->
                    recordThreadRequestTarget(ask.askId, environmentId, rawThreadId)
                    recordAskQuestionId(ask.askId, ask.questionId)
                }
                item.attachments.forEach { att -> recordAttachmentThread(environmentId, rawThreadId, att.id) }
                if (item.kind == ThreadMessageKind.USER) sawNewUserTurn = true
                if (item.kind == ThreadMessageKind.ASSISTANT &&
                    !item.isStreaming &&
                    !item.isNotificationAck &&
                    item.body.isNotBlank() &&
                    !MobileWireFfi.isNoReplySuppressed(item.body)
                ) {
                    latestAssistantExcerpt = LiveGoatCoreClientProjections.plainLine(item.body)
                }
                LiveGoatCoreClientProjections.insertOrDeduplicateDecisionItem(item, parsedItems, prepend = false)
            }
        }
        if (maxSeq > 0L) latestSeqByThread[scopedId] = maxSeq
        val hasResendOrFoldLine = lines.any { line ->
            val t = line.optNonNullString("type").lowercase()
            t == "checkpoint" || t == "request.resolved" ||
                (t == "request.opened" && line.optNonNullString("kind").equals("resend", ignoreCase = true))
        }
        val hasRunBoundaryUpdates = runStartMsById.isNotEmpty() || runFinishMsById.isNotEmpty() || sawAnonymousRunFinish
        val hasCompletedAssistant = parsedItems.any { it.kind == ThreadMessageKind.ASSISTANT && !it.isStreaming && !it.isNotificationAck }
        if (parsedItems.isEmpty() && resolutionObjects.isEmpty() && newlySuppressedIds.isEmpty() &&
            !hasRunBoundaryUpdates && !sawNewReadAt && !hasResendOrFoldLine && !replace
        ) return

        val nowMs = clockMs()
        var settledActiveRun = false
        var startedActiveRun = false
        flow.update { current ->
            val base = current ?: defaultThreadSnapshot(scopedId)
            val nextBoundaries = mergeRunBoundaries(
                existing = if (replace) emptyList() else base.runBoundaries,
                starts = runStartMsById,
                finishes = runFinishMsById,
                closeAllOpen = sawAnonymousRunFinish,
                nowMs = nowMs,
            )
            val nextStreaming = when {
                hasRunBoundaryUpdates -> nextBoundaries.any { it.startedAtEpochMs != null && it.finishedAtEpochMs == null }
                else -> base.isStreaming
            }
            settledActiveRun = hasRunBoundaryUpdates && !nextStreaming
            startedActiveRun = runStartMsById.isNotEmpty() && nextStreaming
            val evictPartial = settledActiveRun || hasCompletedAssistant || sawNewUserTurn || runStartMsById.isNotEmpty()
            val existingFiltered = when {
                replace -> emptyList()
                newlySuppressedIds.isEmpty() -> base.items
                else -> base.items.filterNot { it.id in newlySuppressedIds }
            }
            val merged = LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(
                existingNewestFirst = existingFiltered,
                incomingChronological = parsedItems,
                evictStreamingPlaceholders = evictPartial,
            ).toMutableList()
            for (resObj in resolutionObjects) {
                LiveGoatCoreClientProjections.applyRequestResolution(resObj, merged)
            }
            if (readAtMsByInputId.isNotEmpty()) {
                for (mIdx in merged.indices) {
                    val cur = merged[mIdx]
                    if (cur.kind == ThreadMessageKind.USER && cur.readAtEpochMs == null) {
                        val readAt = readAtMsByInputId[cur.id]
                        if (readAt != null && readAt > 0L) merged[mIdx] = cur.copy(readAtEpochMs = readAt)
                    }
                }
            }
            if (evictPartial) {
                streamingDeltaFlows[scopedId]?.value = ""
                clearRawStreamBuffer(scopedId)
            }
            val liveFold = si.goat.mobile.features.threads.detail.ThreadHeldInputsParser.applyLiveFoldLines(
                existingResends = base.pendingResends,
                existingApprovals = base.pendingApprovals,
                existingUserInputs = base.pendingUserInputs,
                lines = lines,
                replace = replace,
            )
            base.copy(
                items = merged,
                runBoundaries = nextBoundaries,
                isStreaming = nextStreaming,
                isOffline = !isConnected(transportEnvId),
                pendingResends = liveFold.pendingResends,
                pendingApprovals = liveFold.pendingApprovals,
                pendingUserInputs = liveFold.pendingUserInputs,
                hasLoadedHistory = base.hasLoadedHistory || merged.isNotEmpty(),
                loadError = if (merged.isNotEmpty()) null else base.loadError,
            )
        }
        if (settledActiveRun || startedActiveRun || latestAssistantExcerpt != null) {
            updateCardFromThreadEvents(
                environmentId,
                scopedId,
                when {
                    settledActiveRun -> false
                    startedActiveRun -> true
                    else -> null
                },
                latestAssistantExcerpt,
                latestEventTsMs ?: nowMs,
            )
        }
        SettingsThreadStreamDiagnosticsRegistry.recordStreamEvent(
            environmentId = environmentId,
            threadId = scopedId,
            eventKind = if (replace) "lines_replace" else "lines",
            eventCountDelta = lines.size.coerceAtLeast(1),
            isStreaming = when {
                settledActiveRun -> false
                startedActiveRun -> true
                else -> null
            },
            seq = maxSeq.takeIf { it > 0L },
            nowMs = nowMs,
        )
    }

    private fun mergeRunBoundaries(
        existing: List<ThreadRunBoundary>,
        starts: Map<String, Long>,
        finishes: Map<String, Long>,
        closeAllOpen: Boolean = false,
        nowMs: Long = clockMs(),
    ): List<ThreadRunBoundary> {
        if (starts.isEmpty() && finishes.isEmpty() && !closeAllOpen) return existing
        val byId = LinkedHashMap<String, ThreadRunBoundary>(existing.size + starts.size + finishes.size)
        for (b in existing) byId[b.runId] = b
        if (starts.isNotEmpty()) {
            for ((rid, prev) in byId.entries.toList()) {
                if (rid !in starts && prev.finishedAtEpochMs == null) {
                    byId[rid] = prev.copy(finishedAtEpochMs = nowMs)
                }
            }
        }
        for ((rid, startMs) in starts) {
            val prev = byId[rid]
            byId[rid] = ThreadRunBoundary(rid, prev?.startedAtEpochMs ?: startMs, prev?.finishedAtEpochMs)
        }
        for ((rid, finishMs) in finishes) {
            val prev = byId[rid]
            byId[rid] = ThreadRunBoundary(rid, prev?.startedAtEpochMs, finishMs)
        }
        if (closeAllOpen) {
            for ((rid, prev) in byId.entries.toList()) {
                if (prev.finishedAtEpochMs == null && rid !in starts) {
                    byId[rid] = prev.copy(finishedAtEpochMs = nowMs)
                }
            }
        }
        return byId.values.toList()
    }

    /** Resolves the latest read user row ID in a thread snapshot using Rust RS-8 rules. */
    fun latestReadUserRowId(itemsNewestFirst: List<ThreadFeedItem>): String? {
        if (itemsNewestFirst.isEmpty()) return null
        val chronological = itemsNewestFirst.asReversed().map { item ->
            FeedReadReceiptRow(
                id = item.id,
                isUser = item.kind == ThreadMessageKind.USER,
                delivery = if (item.kind == ThreadMessageKind.USER && item.seq != null && item.seq > 0L) {
                    FeedRowDeliveryState.READ
                } else {
                    FeedRowDeliveryState.SENT
                },
            )
        }
        return MobileWireFfi.resolveLatestReadUserRowId(chronological)
    }

    private fun resolveFrameScopeEnv(transportEnvId: String, root: JSONObject): String =
        root.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim().ifEmpty { transportEnvId }
}
