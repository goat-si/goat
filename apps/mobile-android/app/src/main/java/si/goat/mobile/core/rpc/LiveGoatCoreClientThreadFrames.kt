package si.goat.mobile.core.rpc

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.copyWhileShared
import si.goat.mobile.core.ffi.DirectThreadSessionUniFfi
import si.goat.mobile.core.ffi.DirectWave19RoutingAndDeliveryUniFfi
import si.goat.mobile.core.ffi.RustBackfillMachineRef
import si.goat.mobile.core.ffi.RustHistoryBackfillCommand
import si.goat.mobile.core.ffi.RustNormalizedHostFrame
import si.goat.mobile.core.ffi.RustThreadBackfillState
import si.goat.mobile.core.ffi.RustThreadSessionBinding
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.settings.diagnostics.SettingsThreadStreamDiagnosticsRegistry
import si.goat.mobile.features.threads.LiveThreadModels
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedAnswerPhase
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.detail.COMMAND_OUTPUT_STREAM_KIND
import si.goat.mobile.features.threads.detail.ThreadControlCoordinator
import si.goat.mobile.features.threads.detail.ThreadHeldInputsParser
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryClassifier
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser
import si.goat.mobile.features.threads.detail.ThreadReplayGap
import si.goat.mobile.features.threads.detail.withDelivery
import si.goat.mobile.features.threads.detail.withHistory
import si.goat.mobile.features.threads.detail.keepLiveCommandOutput
import java.util.Collections
import java.util.concurrent.ConcurrentHashMap

internal val ALL_HOST_FRAME_WIRE_TYPES: List<String> = listOf(
    "projects", "thread_groups", "external_jobs", "providers", "inbox", "attention", "settings", "cards_reset", "card_changed",
    "card_page", "group_rollups", "cards_changed", "card_removed", "cards_caught_up", "mesh_hello", "phone_hello", "thread_reset",
    "thread_event", "thread_event_batch", "thread_usage", "prompt_suggestion", "thread_live_work", "thread_caught_up", "browser_tab_owner",
    "browser_tab_owners_caught_up", "agent_cursor", "item_started", "text_append", "page", "thread_find_matches",
    "history_backfill", "project_clones", "storage_cleanup_report", "storage_cleanup_run", "artifact_updated",
    "fleet", "fleet_summary", "fleet_delta", "fleet_usage", "fleet_usage_delta", "memory_status", "usage", "host_status",
    "phones", "phone_pairing", "phone_pairing_ended", "phone_invite_ended",
    "machine_check_code", "machine_check_ended", "notification_dismissed",
    "temporary_web_session_alert", "phone_alert", "push_seal_key", "vcs_commits", "vcs_diff", "vcs_patch", "vcs_diff_file_contents",
    "checkpoint_restore", "checkpoint_redo", "git_action_progress", "error", "ping", "client_pong", "command_result", "bot_changed",
    "bot_removed", "bot_work_changed", "proactive_changed", "terminal_output", "terminal_exited", "terminal_resized",
    "terminal_status", "terminal_resume", "workspace_watching", "workspace_changed", "screen_tab_request",
    "screen_browser_policy", "screen_tab_cancel", "show_permission_guide", "close_permission_guide", "pull_request_changed",
    "vcs_status_changed", "vcs_branch_changed", "pull_request_refreshes", "computer_use_state", "appearance_updated",
    "keybindings_updated", "sign_in_changed", "preview_frame", "live_view_control_changed", "live_view_remote_changed",
    "board_update",
)

/**
 * Owns thread stream state, single-writer `P0-08` raw `text_append` buffers, Rust `R-17B`
 * `ThreadSessionHandle` `replayGap` / `history_backfill` tracking, `thread_reset`,
 * `thread_caught_up`, `thread_usage`, `thread_find_matches`, `item_started`, and
 * `thread_event`/`thread_event_batch` projection for [LiveGoatCoreClientFrames].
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
    paceScope: CoroutineScope? = null,
) {
    private val nativeThreadSession: RustThreadSessionBinding? by lazy { DirectThreadSessionUniFfi.create() }
    @Volatile internal var threadSessionOverride: RustThreadSessionBinding? = null
    private fun session(): RustThreadSessionBinding? = threadSessionOverride ?: nativeThreadSession

    private val threadCursorByScopedId = ConcurrentHashMap<String, String>()
    private val liveCoveredInputIdsByThread = ConcurrentHashMap<String, MutableSet<String>>()
    private val liveSuppressedInputIdsByThread = ConcurrentHashMap<String, MutableSet<String>>()
    private val liveInputHumanByThread = ConcurrentHashMap<String, ConcurrentHashMap<String, Boolean>>()
    private val liveReadAtMsByThread = ConcurrentHashMap<String, ConcurrentHashMap<String, Long>>()
    private val nonAssistantStreamItems = ConcurrentHashMap.newKeySet<String>()
    private val rawTextAppendDrivenItems = ConcurrentHashMap.newKeySet<String>()
    /** What is written right now, and the rows that show it. */
    internal val live = LiveTurnWriter(threadFlows, streamingDeltaFlows, clockMs, paceScope)
    private val streamScopeByTransportThread = ConcurrentHashMap<String, String>()

    private val _threadUsageByScopedId = MutableStateFlow<Map<String, ThreadUsageEvent>>(emptyMap())
    val threadUsageByScopedId: StateFlow<Map<String, ThreadUsageEvent>> = _threadUsageByScopedId.asStateFlow()

    private val _threadFindMatchesByScopedId = MutableStateFlow<Map<String, ThreadFindMatchesEvent>>(emptyMap())
    val threadFindMatchesByScopedId: StateFlow<Map<String, ThreadFindMatchesEvent>> = _threadFindMatchesByScopedId.asStateFlow()

    private val _agentCursorsByThread = MutableStateFlow<Map<String, Map<String, JSONObject>>>(emptyMap())
    val agentCursorsByThread: StateFlow<Map<String, Map<String, JSONObject>>> = _agentCursorsByThread.asStateFlow()

    private data class PendingBackfillWaiter(
        val environmentId: String,
        val scopedThreadId: String,
        val deferred: CompletableDeferred<Long?>,
    )

    private val browserTabOwnerEpochByThread = ConcurrentHashMap<String, String>()
    private val pendingBackfillWaiters = ConcurrentHashMap<String, PendingBackfillWaiter>()
    private val agentCursorWatermarkByKey = ConcurrentHashMap<String, Pair<Long, Long>>()
    @Volatile internal var onReplayGap: ((scopedThreadId: String, gap: ThreadReplayGap) -> Unit)? = null
    private val trackedReplayGapThreads = ConcurrentHashMap.newKeySet<String>()

    fun registerBackfillWaiter(
        reqId: String,
        environmentId: String = "",
        scopedThreadId: String = "",
    ): CompletableDeferred<Long?> = CompletableDeferred<Long?>().also { deferred ->
        pendingBackfillWaiters[reqId] = PendingBackfillWaiter(environmentId.trim(), scopedThreadId.trim(), deferred)
    }

    fun removeBackfillWaiter(reqId: String) {
        pendingBackfillWaiters.remove(reqId)
    }

    fun failBackfillWaiter(reqId: String, message: String) {
        if (reqId.isBlank()) return
        pendingBackfillWaiters.remove(reqId)?.deferred?.completeExceptionally(
            IllegalStateException(message.ifBlank { "history_backfill failed" }),
        )
    }

    fun browserTabOwnerEpochFor(scopedThreadId: String): String? = browserTabOwnerEpochByThread[scopedThreadId]

    fun recordBrowserTabOwnerEpoch(scopedThreadId: String, epoch: String) {
        if (scopedThreadId.isNotBlank() && epoch.isNotBlank()) browserTabOwnerEpochByThread[scopedThreadId] = epoch
    }

    fun handleAgentCursor(targetEnv: String, root: JSONObject) {
        val rawThreadId = root.optNullableString("threadId")?.trim().orEmpty()
        val snapshot = root.optJSONObject("snapshot") ?: return
        if (rawThreadId.isEmpty()) return
        val identity = snapshot.optJSONObject("identity")
        val targetId = identity?.optNullableString("targetId")?.trim().orEmpty().ifEmpty { "default" }
        val generation = identity?.optLong("generation", -1L) ?: -1L
        val sequence = identity?.optLong("sequence", -1L) ?: -1L
        val scopedId = HostScopedThreadId.format(targetEnv, rawThreadId)
        if (generation >= 0L && sequence >= 0L) {
            var accepted = false
            agentCursorWatermarkByKey.compute("$scopedId::$targetId") { _, prev ->
                if (prev != null && (generation < prev.first || (generation == prev.first && sequence < prev.second))) {
                    prev
                } else {
                    accepted = true
                    generation to sequence
                }
            }
            if (!accepted) return
        }
        val hidden = snapshot.optNonNullString("phase").equals("hidden", ignoreCase = true)
        _agentCursorsByThread.update { current ->
            val byTarget = (current[scopedId] ?: emptyMap()).toMutableMap()
            if (hidden) byTarget.remove(targetId) else byTarget[targetId] = snapshot
            if (byTarget.isEmpty()) current - scopedId else current + (scopedId to byTarget)
        }
    }

    fun isNonAssistantStreamItem(environmentId: String, threadId: String, itemId: String): Boolean {
        if (itemId.isBlank()) return false
        val scoped = HostScopedThreadId.format(resolveStreamScopeEnv(environmentId, threadId), threadId)
        return "$scoped::$itemId" in nonAssistantStreamItems || "$environmentId::$threadId::$itemId" in nonAssistantStreamItems
    }

    fun isRawTextAppendDriven(environmentId: String, threadId: String, itemId: String): Boolean {
        val scoped = HostScopedThreadId.format(resolveStreamScopeEnv(environmentId, threadId), threadId)
        if (itemId.isNotBlank() &&
            ("$scoped::$itemId" in rawTextAppendDrivenItems || "$environmentId::$threadId::$itemId" in rawTextAppendDrivenItems)
        ) return true
        return "$scoped::*" in rawTextAppendDrivenItems || "$environmentId::$threadId::*" in rawTextAppendDrivenItems
    }

    /** Nothing is written in this thread any more. */
    fun clearRawStreamBuffer(scopedThreadId: String) {
        live.text.end(scopedThreadId)
        val rawTid = HostScopedThreadId.parse(scopedThreadId).threadId
        rawTextAppendDrivenItems.removeAll { it.startsWith("$scopedThreadId::") || (rawTid.isNotEmpty() && it.contains("::$rawTid::")) }
    }

    fun resolveStreamScopeEnv(transportEnvId: String, rawThreadId: String): String =
        streamScopeByTransportThread["$transportEnvId::$rawThreadId"] ?: transportEnvId

    fun threadCursorFor(scopedThreadId: String): String? = threadCursorByScopedId[scopedThreadId]

    fun routeHostFrameViaSession(environmentId: String, rawJson: String): RustNormalizedHostFrame? =
        runCatching { session()?.routeHostFrameJson(environmentId, rawJson) }.getOrNull()

    fun replayGapState(environmentId: String, rawThreadId: String): RustThreadBackfillState? =
        runCatching { session()?.replayGapState(environmentId, rawThreadId) }.getOrNull()

    /** Goes on filling a gap that was given up, for example without a connection. */
    fun continueReplayGap(scoped: HostScopedThreadId) {
        val gap = replayGapState(scoped.environmentId, scoped.threadId)?.replayGap ?: return
        onReplayGap?.invoke(scoped.compositeId, ThreadReplayGap(gap.fromSeq, gap.toSeq))
    }

    fun forgetReplayGap(scoped: HostScopedThreadId) {
        runCatching { session()?.clearReplayGap(scoped.environmentId, scoped.threadId) }
    }

    fun beginHistoryBackfill(
        environmentId: String,
        rawThreadId: String,
        reqId: String,
        machine: RustBackfillMachineRef? = null,
        limit: Int = 100,
        maxBytes: Int? = null,
    ): RustHistoryBackfillCommand? {
        trackedReplayGapThreads.add(HostScopedThreadId.format(environmentId, rawThreadId))
        return runCatching { session()?.beginHistoryBackfill(environmentId, rawThreadId, reqId, machine, limit, maxBytes) }.getOrNull()
    }

    fun failHistoryBackfill(environmentId: String, rawThreadId: String, reqId: String, errorMessage: String): Boolean =
        runCatching { session()?.failHistoryBackfill(environmentId, rawThreadId, reqId, errorMessage) == true }.getOrDefault(false)

    fun reconcilePageReadWithReplayGap(
        environmentId: String,
        rawThreadId: String,
        requestedBeforeSeq: Long?,
        lineSeqs: List<Long>,
        hasMore: Boolean,
        isInternal: Boolean = false,
    ): RustThreadBackfillState? = runCatching {
        session()?.reconcilePageReadWithReplayGap(environmentId, rawThreadId, requestedBeforeSeq, lineSeqs, hasMore, isInternal)
    }.getOrNull()

    fun noteThreadWindowEvicted(environmentId: String, rawThreadId: String, oldestRetainedSeq: Long): RustThreadBackfillState? =
        runCatching { session()?.noteThreadWindowEvicted(environmentId, rawThreadId, oldestRetainedSeq) }.getOrNull()

    fun evictThread(scopedId: String) {
        val parsed = HostScopedThreadId.parse(scopedId)
        if (parsed.environmentId.isNotBlank() && parsed.threadId.isNotBlank()) {
            runCatching { session()?.clearReplayGap(parsed.environmentId, parsed.threadId) }
        }
        trackedReplayGapThreads.remove(scopedId)
        threadCursorByScopedId.remove(scopedId)
        threadModels.remove(scopedId)
        InheritedHistoryStore.remove(scopedId)
        ThreadLogFactsStore.remove(parsed.threadId)
        liveCoveredInputIdsByThread.remove(scopedId)
        liveSuppressedInputIdsByThread.remove(scopedId)
        liveInputHumanByThread.remove(scopedId)
        liveReadAtMsByThread.remove(scopedId)
        browserTabOwnerEpochByThread.remove(scopedId)
        nonAssistantStreamItems.removeAll { it.startsWith("$scopedId::") }
        agentCursorWatermarkByKey.keys.removeAll { it.startsWith("$scopedId::") }
        _threadUsageByScopedId.update { it - scopedId }
        _threadFindMatchesByScopedId.update { it - scopedId }
        _agentCursorsByThread.update { it - scopedId }
        clearRawStreamBuffer(scopedId)
        live.forget(scopedId)
    }

    fun clearEnvironment(environmentId: String) {
        val cleanEnv = environmentId.trim()
        trackedReplayGapThreads.copyWhileShared().forEach { scopedId ->
            val parsed = HostScopedThreadId.parse(scopedId, cleanEnv)
            if (parsed.environmentId == cleanEnv) {
                runCatching { session()?.clearReplayGap(parsed.environmentId, parsed.threadId) }
                trackedReplayGapThreads.remove(scopedId)
            }
        }
        threadCursorByScopedId.keys.removeAll { HostScopedThreadId.parse(it, cleanEnv).environmentId == cleanEnv }
        liveReadAtMsByThread.keys.removeAll { HostScopedThreadId.parse(it, cleanEnv).environmentId == cleanEnv }
        browserTabOwnerEpochByThread.keys.removeAll { HostScopedThreadId.parse(it, cleanEnv).environmentId == cleanEnv }
        agentCursorWatermarkByKey.keys.removeAll { key ->
            val scoped = key.substringBeforeLast("::")
            HostScopedThreadId.parse(scoped, cleanEnv).environmentId == cleanEnv
        }
        _threadUsageByScopedId.update { map -> map.filterKeys { HostScopedThreadId.parse(it, cleanEnv).environmentId != cleanEnv } }
        _threadFindMatchesByScopedId.update { map -> map.filterKeys { HostScopedThreadId.parse(it, cleanEnv).environmentId != cleanEnv } }
        _agentCursorsByThread.update { map -> map.filterKeys { HostScopedThreadId.parse(it, cleanEnv).environmentId != cleanEnv } }
        pendingBackfillWaiters.entries.copyWhileShared().forEach { (reqId, waiter) ->
            if (waiter.environmentId == cleanEnv ||
                (waiter.scopedThreadId.isNotEmpty() && HostScopedThreadId.parse(waiter.scopedThreadId, cleanEnv).environmentId == cleanEnv)
            ) {
                failBackfillWaiter(reqId, "environment cleared")
            }
        }
    }

    fun handleThreadReset(environmentId: String, root: JSONObject) {
        val rawThreadId = root.optNullableString("threadId")?.trim().orEmpty()
        if (rawThreadId.isEmpty()) return
        val scopedId = HostScopedThreadId.format(environmentId, rawThreadId)
        pendingBackfillWaiters.entries.copyWhileShared().forEach { (reqId, waiter) ->
            if (waiter.scopedThreadId == scopedId) failBackfillWaiter(reqId, "thread reset")
        }
        val written = live.text.answersByRow(scopedId)
        latestSeqByThread.remove(scopedId)
        evictThread(scopedId); ThreadLogNotes.forget(rawThreadId)
        onThreadReset(scopedId)
        val isGone = root.optNullableString("reason") == "thread_missing"
        threadFlows[scopedId]?.update { current ->
            if (!isGone && !current?.items.isNullOrEmpty()) current!!.awaitingNewLog(written, clockMs())
            else (current ?: defaultThreadSnapshot(scopedId)).copy(
                items = emptyList(),
                runBoundaries = emptyList(),
                pendingResends = emptyList(),
                pendingApprovals = emptyList(),
                pendingUserInputs = emptyList(), gaps = emptyList(),
                hasLoadedHistory = false,
                hasMoreHistory = false,
                oldestSeq = null,
                loadError = null,
                isStreaming = false,
                outdated = null,
            )
        }
        SettingsThreadStreamDiagnosticsRegistry.recordStreamEvent(
            environmentId = environmentId, threadId = scopedId, eventKind = "reset", isStreaming = false, nowMs = clockMs(),
        )
    }

    /** The replay is over: what it was to bring is here, except for the lines the computer says it left out. */
    fun noteReplayGap(scopedId: String, closed: LiveThreadCoverage.Hole?, left: ThreadReplayGap?) {
        if (closed == null && left == null) return
        threadFlows[scopedId]?.update { shown ->
            val gaps = if (closed == null) shown?.gaps else shown?.gaps?.without(closed.after + 1, closed.before - 1)
            shown?.copy(gaps = if (left == null) gaps.orEmpty() else gaps.orEmpty().withGap(left.fromSeq - 1, left.toSeq + 1))
        }
    }

    fun handleThreadCaughtUp(
        environmentId: String,
        rawJson: String,
        root: JSONObject,
        canonicalScopeEnv: String? = null,
        newestSeq: Long = 0L,
    ) {
        val projectedRoot = MobileWireFfi.projectThreadCaughtUpJson(rawJson)?.let { runCatching { JSONObject(it) }.getOrNull() }
        val rawThreadId = projectedRoot?.optNonNullString("threadId")?.trim().orEmpty()
            .ifEmpty { root.optNonNullString("threadId").trim() }
        if (rawThreadId.isEmpty()) return
        val machineNodeId = canonicalScopeEnv?.trim()?.takeIf(String::isNotEmpty)
            ?: projectedRoot?.optJSONObject("machine")?.optNonNullString("nodeId")?.trim()?.takeIf(String::isNotEmpty)
            ?: resolveFrameScopeEnv(environmentId, root)
        val scopedId = HostScopedThreadId.format(machineNodeId, rawThreadId)
        live.flush(scopedId)
        trackedReplayGapThreads.add(scopedId)
        val backfillState = runCatching { session()?.applyThreadCaughtUpJson(machineNodeId, rawJson) }.getOrNull()
        val hasReplayGap = backfillState?.replayGap != null || (root.has("replayGap") && !root.isNull("replayGap"))
        val cursorJson = root.optJSONObject("cursor")?.toString() ?: projectedRoot?.let { proj ->
            val epoch = proj.optNonNullString("cursorEpoch").ifEmpty { proj.optNonNullString("cursor_epoch") }
            val seq = proj.optLong("cursorSeq", proj.optLong("cursor_seq", -1L))
            if (epoch.isNotEmpty() || seq >= 0L) JSONObject().put("epoch", epoch).put("seq", seq.coerceAtLeast(0L)).toString() else null
        }
        if (!cursorJson.isNullOrBlank()) {
            threadCursorByScopedId[scopedId] = cursorJson
            onThreadCursorUpdatedProvider()?.invoke(environmentId, scopedId, cursorJson)
        }
        // An older gap can still be open, when the parts of it did not arrive.
        (ThreadReplayGap.of(root) ?: backfillState?.replayGap?.let { ThreadReplayGap(it.fromSeq, it.toSeq) })?.let { gap -> onReplayGap?.invoke(scopedId, gap) }
        root.optJSONObject("inheritedHistory")?.let { InheritedHistoryStore.receiveFirst(scopedId, it) { source, id -> recordAttachmentThread(machineNodeId, source, id) } }
        // The new log is empty. When it has lines, they or a page take the place of the old rows.
        if (!hasReplayGap && backfillState?.hasOlder != true) threadFlows[scopedId]?.update { it?.forNewLog() }
        val fold = root.optJSONObject("fold")
        val caughtUpSeq = root.optJSONObject("cursor")?.optLong("seq", -1L)?.takeIf { it >= 0L }
            ?: projectedRoot?.optLong("cursorSeq", projectedRoot.optLong("cursor_seq", -1L))?.takeIf { it >= 0L }
        // A hub passes the owner's card on as it is, so only the frame says that another computer sent it.
        val report = fold?.let(ThreadRunState::ofFold)
            ?: root.optJSONObject("card")?.let { ThreadRunState.ofCard(it, isRelayed = root.optJSONObject("machine") != null) }
        // A page can have brought newer lines already.
        if (report != null && (caughtUpSeq == null || caughtUpSeq >= newestSeq)) {
            val written = if (report.runId == null) live.text.rowIds(scopedId).also { clearRawStreamBuffer(scopedId) } else emptySet()
            threadFlows[scopedId]?.update { current -> current?.let { ThreadRunState.apply(report, it.withoutRows(written), clockMs()) } }
        }
        if (fold != null) {
            val foldProj = ThreadHeldInputsParser.parseFold(fold)
            ThreadLogNotes.recordFold(rawThreadId, fold, root.optJSONObject("cursor")?.optLong("seq", -1L)?.takeIf { it >= 0L })
            val serverQueueState = ServerQueueAndHoldStore.recordFold(scopedId, fold)
            threadFlows[scopedId]?.update { current ->
                if (current == null) null else {
                    val localOnly = current.outbox.filterNot { ThreadControlCoordinator.isServerQueuedInputId(it.id) }
                    val mergedOutbox = ServerQueueAndHoldStore.mergeOutbox(serverQueueState.queuedInputs, localOnly)
                    val nextHasMore = current.hasMoreHistory || hasReplayGap || (backfillState?.hasOlder == true)
                    val items = current.items.withoutAskedAnew(rawThreadId)
                    if (items === current.items && current.pendingResends == foldProj.pendingResends &&
                        current.pendingApprovals == foldProj.pendingApprovals &&
                        current.pendingUserInputs == foldProj.pendingUserInputs &&
                        current.outbox == mergedOutbox && current.hasMoreHistory == nextHasMore
                    ) current else current.copy(
                        items = items, pendingResends = foldProj.pendingResends,
                        pendingApprovals = foldProj.pendingApprovals,
                        pendingUserInputs = foldProj.pendingUserInputs,
                        outbox = mergedOutbox,
                        hasMoreHistory = nextHasMore,
                    )
                }
            }
        } else if (hasReplayGap || backfillState?.hasOlder == true) {
            threadFlows[scopedId]?.update { cur -> if (cur == null || cur.hasMoreHistory) cur else cur.copy(hasMoreHistory = true) }
        }
        SettingsThreadStreamDiagnosticsRegistry.recordStreamEvent(
            environmentId = machineNodeId, threadId = scopedId, eventKind = "caught_up",
            isStreaming = report?.let { it.runId != null }, seq = caughtUpSeq, nowMs = clockMs(),
        )
    }

    fun handleHistoryBackfill(
        environmentId: String,
        rawJson: String,
        root: JSONObject,
        canonicalScopeEnv: String? = null,
    ) {
        val rawThreadId = root.optNullableString("threadId")?.trim().orEmpty()
        if (rawThreadId.isEmpty()) return
        val reqId = root.optNullableString("reqId")?.trim().orEmpty()
        val targetEnv = canonicalScopeEnv?.trim()?.takeIf(String::isNotEmpty) ?: resolveFrameScopeEnv(environmentId, root)
        val scopedId = HostScopedThreadId.format(targetEnv, rawThreadId)
        val rustApplied = runCatching { session()?.applyHistoryBackfillJson(targetEnv, rawJson) }.getOrNull()
        if (rustApplied != null && !rustApplied.applied) return
        val lines = root.optJSONArray("lines")?.let(::collectJsonObjects).orEmpty()
        val minAppliedSeq = lines.mapNotNull { it.optLong("seq", 0L).takeIf { s -> s > 0L } }.minOrNull()
        val past = LiveGoatCoreClientFeedParser.parseThreadPage(rawJson)
        past.items.forEach { item ->
            (item.approval?.approvalId ?: item.ask?.askId)?.let { recordThreadRequestTarget(it, targetEnv, rawThreadId) }
            item.attachments.forEach { recordAttachmentThread(targetEnv, rawThreadId, it.id) }
        }
        val known = ThreadLogFactsStore.outcomesFor(rawThreadId)
        val hasOlder = rustApplied?.hasOlder ?: root.optBoolean("hasMore", false)
        val written = live.logHolds(scopedId, past.items)
        threadFlows.getOrPut(scopedId) { MutableStateFlow(defaultThreadSnapshot(scopedId)) }.update { current ->
            (current ?: defaultThreadSnapshot(scopedId)).forNewLog().withoutRows(written).withHistory(past.items.withoutAskedAnew(rawThreadId), past.runBoundaries, known, hasOlder)
                .let { if (minAppliedSeq == null) it else it.copy(gaps = it.gaps.without(minAppliedSeq, past.maxSeq)) }
        }
        if (reqId.isNotEmpty()) pendingBackfillWaiters.remove(reqId)?.deferred?.complete(minAppliedSeq)
    }

    fun handleThreadUsage(targetEnv: String, root: JSONObject) {
        val rawThreadId = root.optNullableString("threadId")?.trim().orEmpty()
        val usage = root.optJSONObject("usage") ?: return
        if (rawThreadId.isEmpty()) return
        val scopedId = HostScopedThreadId.format(targetEnv, rawThreadId)
        val event = ThreadUsageEvent(
            scopedThreadId = scopedId,
            subId = root.optNonNullString("subId"),
            usageJson = usage,
            updatedAt = root.optNonNullString("updatedAt"),
        )
        _threadUsageByScopedId.update { it + (scopedId to event) }
    }

    fun handleThreadFindMatches(targetEnv: String, root: JSONObject) {
        val rawThreadId = root.optNullableString("threadId")?.trim().orEmpty()
        if (rawThreadId.isEmpty()) return
        val scopedId = HostScopedThreadId.format(targetEnv, rawThreadId)
        val event = ThreadFindMatchesEvent(
            reqId = root.optNonNullString("reqId"),
            scopedThreadId = scopedId,
            total = root.optInt("total", 0).coerceAtLeast(0),
            truncated = root.optBoolean("truncated", false),
            incomplete = root.optBoolean("incomplete", false),
            scannedThroughSeq = root.optLong("scannedThroughSeq", 0L).coerceAtLeast(0L),
            matchesJson = root.optJSONArray("matches") ?: JSONArray(),
        )
        _threadFindMatchesByScopedId.update { it + (scopedId to event) }
    }

    fun handleItemStarted(transportEnvId: String, root: JSONObject) {
        val rawThreadId = root.optNonNullString("threadId").trim()
        val itemObj = root.optJSONObject("item") ?: return
        if (rawThreadId.isEmpty()) return
        val scopedEnv = resolveFrameScopeEnv(transportEnvId, root)
        val scopedId = HostScopedThreadId.format(scopedEnv, rawThreadId)
        val runId = root.optNonNullString("runId").trim().ifEmpty { itemObj.optNonNullString("runId").trim().ifEmpty { null } }
        // The start of an item that is done already came late. Only an agent of the provider can go on after its end.
        val isWorking = threadFlows[scopedId]?.value?.let { it.forLiveItem(runId) != null } ?: true
        val isDone = !isWorking || live.text.isFinished(scopedId, itemObj.optNonNullString("id").trim(), runId)
        if (isDone && itemObj.optNonNullString("type") != "subagent") return
        val tsMs = LiveGoatCoreClientFeedParser.extractTimestampMs(itemObj) ?: clockMs()
        val startedObj = JSONObject(itemObj.toString()).put("id", ThreadItemIds.rowId(rawThreadId, itemObj, runId)).apply { if (!has("status") || isNull("status")) put("status", "running") }
        ThreadLogFactsStore.noteShown(rawThreadId, startedObj.getString("id"), itemObj.optNonNullString("startedAt"), latestSeqByThread[scopedId] ?: 0L)
        val parsed = LiveGoatCoreClientItemParser.parseCompletedTurnItem(
            item = startedObj, seq = 0L, index = 0, timestampLabel = "now", runId = runId, tsMs = tsMs, hostRequestIdByItemId = emptyMap(), runStartMsById = emptyMap(),
        ) ?: return
        val runningItem = parsed.copy(
            isStreaming = parsed.kind == ThreadMessageKind.ASSISTANT,
            toolCall = parsed.toolCall?.copy(status = ToolCallStatus.RUNNING),
        )
        val flow = threadFlows.getOrPut(scopedId) { MutableStateFlow(defaultThreadSnapshot(scopedId)) }
        live.flush(scopedId)
        flow.update { current ->
            val base = (current ?: defaultThreadSnapshot(scopedId)).let { it.forLiveItem(runId) ?: it }
            val started = keepLiveCommandOutput(base.items, runningItem)
            val merged = LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(base.items, listOf(started), false)
            base.copy(items = merged, isStreaming = isWorking || base.isStreaming, isOffline = !isConnected(transportEnvId), hasLoadedHistory = true, loadError = null)
        }
        SettingsThreadStreamDiagnosticsRegistry.recordStreamEvent(
            environmentId = scopedEnv, threadId = scopedId, eventKind = "item_started", isStreaming = true, nowMs = tsMs,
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
        if (itemId.isNotEmpty()) ThreadLogFactsStore.noteShown(rawThreadId, live.rowId(scopedId, itemId), startedAt = null, latestSeqByThread[scopedId] ?: 0L)
        // Too late: the log has the whole item, or the end of its turn.
        val isLate = itemId.isNotEmpty() && (live.isFinished(scopedId, itemId) || threadFlows[scopedId]?.value?.let { it.forLiveItem() == null } == true)
        if (!MobileWireFfi.isAssistantMarkdownStream(streamKind)) {
            if (itemId.isNotEmpty()) {
                nonAssistantStreamItems.add("$scopedId::$itemId")
                nonAssistantStreamItems.add("$transportEnvId::$rawThreadId::$itemId")
                rawTextAppendDrivenItems.add("$scopedId::$itemId")
                rawTextAppendDrivenItems.add("$transportEnvId::$rawThreadId::$itemId")
            }
            if (itemId.isNotEmpty() && !isLate) when (streamKind) {
                COMMAND_OUTPUT_STREAM_KIND -> live.writeOutput(scopedId, itemId, live.step(transportEnvId, scopedId, itemId, root))
                in REASONING_STREAM_KINDS -> live.write(scopedId, itemId, isAnswer = false, live.step(transportEnvId, scopedId, itemId, root))
            }
            SettingsThreadStreamDiagnosticsRegistry.recordStreamEvent(
                environmentId = scopedEnv, threadId = scopedId, eventKind = "delta_non_assistant",
                deltaChars = root.optNonNullString("text").length, isStreaming = true, nowMs = clockMs(),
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
        if (isLate) return
        val step = live.step(transportEnvId, scopedId, itemId, root)
        if (step is TextAppendStep.Gap) return
        val replace = step is TextAppendStep.Replace
        val text = if (step is TextAppendStep.Add) step.text else root.optNonNullString("text")
        // Only the raw frames fill the text flow (P0-08), so the same words from Rust, which come on their own way, never double them.
        live.write(scopedId, itemId, isAnswer = true, step)
        SettingsThreadStreamDiagnosticsRegistry.recordStreamEvent(
            environmentId = scopedEnv, threadId = scopedId, eventKind = if (replace) "delta_replace" else "delta",
            deltaChars = text.length, isStreaming = true, nowMs = clockMs(),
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
        live.text.keepShownDuring(scopedId) { applyLines(scopedId, environmentId, rawThreadId, lines, replace, transportEnvId) }
    }

    private fun applyLines(
        scopedId: String,
        environmentId: String,
        rawThreadId: String,
        incoming: List<JSONObject>,
        replace: Boolean,
        transportEnvId: String,
    ) {
        val flow = threadFlows.getOrPut(scopedId) { MutableStateFlow(defaultThreadSnapshot(scopedId)) }
        var maxSeq = latestSeqByThread[scopedId] ?: 0L
        val hostRequestIdByItemId = LinkedHashMap<String, String>()
        val runStartMsById = LinkedHashMap<String, Long>()
        val runFinishMsById = LinkedHashMap<String, Long>()
        val coveredInputIds = liveCoveredInputIdsByThread.computeIfAbsent(scopedId) { Collections.newSetFromMap(ConcurrentHashMap()) }
        val suppressedInputIds = liveSuppressedInputIdsByThread.computeIfAbsent(scopedId) { Collections.newSetFromMap(ConcurrentHashMap()) }
        val inputHumanMap = liveInputHumanByThread.computeIfAbsent(scopedId) { ConcurrentHashMap() }
        val readAtMsByInputId = liveReadAtMsByThread.computeIfAbsent(scopedId) { ConcurrentHashMap() }
        if (replace) { readAtMsByInputId.clear(); ThreadLogFactsStore.remove(rawThreadId); ThreadLogNotes.forget(rawThreadId) }
        val lines = incoming.map { ThreadItemIds.withRowId(rawThreadId, it) }
        ThreadLogNotes.record(rawThreadId, lines)
        val deliveries = ThreadLogFactsStore.record(rawThreadId, lines)
        var sawSteering = false
        val newlySuppressedIds = HashSet<String>()
        var sawNewReadAt = false
        var sawAnonymousRunFinish = false
        var sawNewUserTurn = false
        var latestAssistantExcerpt: String? = null
        var latestEventTsMs: Long? = null

        fun lineInputId(line: JSONObject): String = line.optNonNullString("inputId").trim().ifEmpty { line.optNonNullString("id").trim() }
        fun suppressInput(line: JSONObject) {
            lineInputId(line).takeIf(String::isNotEmpty)?.let { suppressedInputIds.add(it); newlySuppressedIds.add(it) }
        }

        for (line in lines) {
            val tag = line.optNonNullString("type").lowercase()
            val tsMs = LiveGoatCoreClientFeedParser.extractTimestampMs(line)
            if (tsMs != null && (latestEventTsMs == null || tsMs > latestEventTsMs)) latestEventTsMs = tsMs
            when (tag) {
                "input.accepted" -> lineInputId(line).takeIf(String::isNotEmpty)?.let {
                    inputHumanMap[it] = LiveGoatCoreClientItemParser.isHumanInputAccepted(line)
                }
                "input.steering" -> sawSteering = true
                "input.cancelled", "input.dropped" -> suppressInput(line)
                "input.changed" -> if (line.optBoolean("cancelled", false)) suppressInput(line)
                "input.delivered" -> {
                    val outcome = line.optNonNullString("outcome")
                    if (outcome.equals("refused", ignoreCase = true)) suppressInput(line)
                    else if (outcome.equals("accepted", ignoreCase = true)) {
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
                        nested.optNonNullString("messageId").trim().takeIf(String::isNotEmpty)?.let(coveredInputIds::add)
                        nested.optNonNullString("id").trim().takeIf(String::isNotEmpty)?.let(coveredInputIds::add)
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
                threadModels.line(scopedId, incoming[index])
                maxSeq = seq
            } else if (ServerQueueAndHoldStore.isQueueLifecycleTag(lineTag) && ServerQueueAndHoldStore.applyLiveLine(scopedId, line)) {
                val serverQueued = ServerQueueAndHoldStore.serverQueuedFor(scopedId)
                threadFlows[scopedId]?.update { cur ->
                    if (cur == null) null else {
                        val localOnly = cur.outbox.filterNot { ThreadControlCoordinator.isServerQueuedInputId(it.id) }
                        cur.copy(outbox = ServerQueueAndHoldStore.mergeOutbox(serverQueued, localOnly))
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
                val isSuppressedAssistant = ThreadInternalDeliveryClassifier.isSuppressedAssistantMessage(item.body, streaming = false)
                if (item.kind == ThreadMessageKind.ASSISTANT && !item.isStreaming && item.stallNotice == null &&
                    item.attachments.isEmpty() && item.artifacts.isEmpty() && item.toolCall == null &&
                    item.subagent == null && item.diff == null && item.approval == null && item.ask == null &&
                    isSuppressedAssistant
                ) return@let
                item.approval?.approvalId?.let { recordThreadRequestTarget(it, environmentId, rawThreadId) }
                item.ask?.let { ask ->
                    recordThreadRequestTarget(ask.askId, environmentId, rawThreadId)
                    recordAskQuestionId(ask.askId, ask.questionId)
                }
                item.attachments.forEach { att -> recordAttachmentThread(environmentId, rawThreadId, att.id) }
                if (item.kind == ThreadMessageKind.USER) sawNewUserTurn = true
                if (item.kind == ThreadMessageKind.ASSISTANT && !item.isStreaming && !item.isNotificationAck &&
                    item.phase != ThreadFeedAnswerPhase.COMMENTARY && item.body.isNotBlank() && !isSuppressedAssistant
                ) {
                    latestAssistantExcerpt = LiveGoatCoreClientProjections.plainLine(ThreadRemoteReportsParser.visibleAssistantReply(item.body, false))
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
        val finished = live.end(scopedId, incoming, runStartMsById, runFinishMsById, sawAnonymousRunFinish, hasCompletedAssistant) { clearRawStreamBuffer(scopedId) }
        // A finished item takes the place of its live row. Only one that shows nothing leaves none behind.
        val writtenRows = finished - parsedItems.mapTo(HashSet()) { it.id }
        if (parsedItems.isEmpty() && resolutionObjects.isEmpty() && newlySuppressedIds.isEmpty() && writtenRows.isEmpty() &&
            !hasRunBoundaryUpdates && !sawNewReadAt && !sawSteering && !hasResendOrFoldLine && !replace
        ) return

        val nowMs = clockMs()
        var settledActiveRun = false
        var startedActiveRun = false
        val startsRun = runStartMsById.isNotEmpty()
        flow.update { current ->
            val base = (current ?: defaultThreadSnapshot(scopedId)).forNewLog()
            val nextBoundaries = ThreadPageMerge.liveRuns(
                if (replace) emptyList() else base.runBoundaries, runStartMsById, runFinishMsById, sawAnonymousRunFinish, nowMs,
            )
            val nextStreaming = if (hasRunBoundaryUpdates) nextBoundaries.openRun() != null else base.isStreaming
            settledActiveRun = hasRunBoundaryUpdates && !nextStreaming
            startedActiveRun = runStartMsById.isNotEmpty() && nextStreaming
            // Only the turn ends everything that is written. A finished item ends its own text, and a message of the person ends none.
            val endsText = settledActiveRun || startsRun
            val dropsNative = hasCompletedAssistant || sawNewUserTurn
            val existingFiltered = if (replace) emptyList() else base.withoutRows(writtenRows).items
                .filterNot { it.id in newlySuppressedIds || (dropsNative && it.id.startsWith("stream-")) }
                .let { if (endsText) it.withoutLiveText() else it }
            val merged = LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(existingFiltered, parsedItems, endsText).withoutAskedAnew(rawThreadId).toMutableList()
            resolutionObjects.forEach { LiveGoatCoreClientProjections.applyRequestResolution(it, merged) }
            if (deliveries.isNotEmpty()) for (mIdx in merged.indices) merged[mIdx] = merged[mIdx].withDelivery(deliveries)
            if (readAtMsByInputId.isNotEmpty()) {
                for (mIdx in merged.indices) {
                    val cur = merged[mIdx]
                    if (cur.kind == ThreadMessageKind.USER && cur.readAtEpochMs == null) {
                        readAtMsByInputId[cur.id]?.takeIf { it > 0L }?.let { merged[mIdx] = cur.copy(readAtEpochMs = it) }
                    }
                }
            }
            val liveFold = ThreadHeldInputsParser.applyLiveFoldLines(
                base.pendingResends, base.pendingApprovals, base.pendingUserInputs, lines, replace,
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
                environmentId, scopedId,
                when { settledActiveRun -> false; startedActiveRun -> true; else -> null },
                latestAssistantExcerpt, latestEventTsMs ?: nowMs,
            )
        }
        SettingsThreadStreamDiagnosticsRegistry.recordStreamEvent(
            environmentId = environmentId, threadId = scopedId, eventKind = if (replace) "lines_replace" else "lines",
            eventCountDelta = lines.size.coerceAtLeast(1),
            isStreaming = when { settledActiveRun -> false; startedActiveRun -> true; else -> null },
            seq = maxSeq.takeIf { it > 0L }, nowMs = nowMs,
        )
    }

    /** Resolves the latest read user row ID in a thread snapshot using Rust RS-8 rules. */
    fun latestReadUserRowId(itemsNewestFirst: List<ThreadFeedItem>): String? {
        if (itemsNewestFirst.isEmpty()) return null
        val chronological = itemsNewestFirst.asReversed().map { item ->
            FeedReadReceiptRow(
                id = item.id,
                isUser = item.kind == ThreadMessageKind.USER,
                delivery = if (item.kind == ThreadMessageKind.USER && item.seq != null && item.seq > 0L) FeedRowDeliveryState.READ else FeedRowDeliveryState.SENT,
            )
        }
        return MobileWireFfi.resolveLatestReadUserRowId(chronological)
    }

    private fun resolveFrameScopeEnv(transportEnvId: String, root: JSONObject): String =
        root.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim().ifEmpty { transportEnvId }

    private companion object {
        val REASONING_STREAM_KINDS = setOf("reasoning_text", "reasoning_summary_text")
    }
}
