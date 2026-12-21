package si.goat.mobile.features.devtools

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseTerminalSession
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevParsers.parseTerminalSnapshot
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_TERMINAL_CLEAR
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_TERMINAL_CLOSE
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_TERMINAL_INPUT
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_TERMINAL_LIST
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_TERMINAL_OPEN
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_TERMINAL_RESIZE
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.METHOD_TERMINAL_RESTART
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.TOPIC_SUBSCRIBE_TERMINAL
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.chunkTerminalInputUtf16
import si.goat.mobile.features.threads.ThreadsTerminalSummary
import java.util.concurrent.ConcurrentHashMap

/**
 * Cohesive Terminal RPC, subscription lifecycle, and UTF-16 chunked input operations backing
 * [LiveGoatCoreClientDevSurfaces].
 */
internal class LiveGoatCoreClientDevSurfacesTerminal(
    private val owner: LiveGoatCoreClientDevSurfaces,
    private val subscribeTopic: (String, String?, String, JSONObject?) -> Boolean,
    private val sendFireAndForget: (String?, JSONObject) -> Boolean,
    private val terminalState: LiveTerminalFrameState,
    private val terminalsStore: LiveThreadsTerminalsStore?,
    private val runtime: LiveGoatCoreClientRuntime?,
    private val subscribeTopicWithId: ((String, String?, String, JSONObject?) -> String?)?,
    private val unsubscribeTopic: ((String?, String) -> Unit)?,
) {
    private data class ActiveTerminalSub(val environmentId: String?, val subId: String)

    private data class SessionRouteContext(
        val existing: TerminalSessionItem?,
        val targetEnv: String?,
        val transportEnv: String?,
        val machineRef: JSONObject?,
    )

    private val activeTerminalSubs = ConcurrentHashMap<String, ActiveTerminalSub>()

    private fun resolveSessionContext(sessionId: String): SessionRouteContext {
        val existing = terminalState.getSession(sessionId)
        val targetEnv = existing?.environmentId?.ifBlank { null }
        val (transportEnv, machineRef) = owner.resolveRoute(targetEnv)
        return SessionRouteContext(existing, targetEnv, transportEnv, machineRef)
    }

    private fun unsubscribeTerminalSubscription(sessionId: String) {
        val existing = activeTerminalSubs.remove(sessionId) ?: return
        val unsub = unsubscribeTopic
        if (unsub != null) unsub(existing.environmentId, existing.subId)
        else runtime?.unsubscribeOnHost(existing.environmentId, existing.subId)
    }

    private fun subscribeTerminalSessionOnHost(
        sessionId: String,
        targetEnv: String?,
        rawThreadId: String?,
        cols: Int,
        rows: Int,
    ): Boolean {
        unsubscribeTerminalSubscription(sessionId)
        val (transportEnv, machineRef) = owner.resolveRoute(targetEnv)
        val params = JSONObject().apply {
            put("terminalId", sessionId)
            put("cols", cols.coerceIn(20, 500))
            put("rows", rows.coerceIn(5, 200))
            put("resizeNotifications", true)
            rawThreadId?.takeIf { it.isNotBlank() }?.let { put("threadId", it) }
            machineRef?.let { put("machine", it) }
        }
        val scopeId = "terminal:$sessionId"
        val withId = subscribeTopicWithId
        val subId = when {
            withId != null -> withId(scopeId, transportEnv, TOPIC_SUBSCRIBE_TERMINAL, params)
            runtime != null -> runtime.subscribeOnHostWithId(scopeId, transportEnv, TOPIC_SUBSCRIBE_TERMINAL, params)
            else -> if (subscribeTopic(scopeId, transportEnv, TOPIC_SUBSCRIBE_TERMINAL, params)) scopeId else null
        } ?: return false
        activeTerminalSubs[sessionId] = ActiveTerminalSub(transportEnv, subId)
        return true
    }

    suspend fun loadTerminalSnapshot(threadId: String?): CoreValueResult<TerminalSnapshot> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val rawTid = parsed?.threadId?.takeIf { it.isNotEmpty() }
            ?: return CoreValueResult.Failure("Thread ID is required for terminal_list.")
        val targetEnv = parsed.environmentId.ifBlank { null }
        val (transportEnv, machineRef) = owner.resolveRoute(targetEnv)
        val params = JSONObject().apply {
            put("threadId", rawTid)
            machineRef?.let { put("machine", it) }
        }
        return owner.mapRpc(transportEnv, METHOD_TERMINAL_LIST, params, cid = owner.freshCid()) { raw ->
            val snapshot = parseTerminalSnapshot(raw)
            val normalized = snapshot.sessions.map { session ->
                session.copy(
                    environmentId = session.environmentId.ifBlank { targetEnv.orEmpty() },
                    threadId = session.threadId.ifBlank { rawTid },
                )
            }
            terminalState.seedSessions(targetEnv.orEmpty(), normalized)
            val merged = normalized.map { terminalState.getSession(it.sessionId) ?: it }
            terminalsStore?.recordListedForThread(targetEnv.orEmpty(), rawTid, merged)
            snapshot.copy(
                activeSessionId = snapshot.activeSessionId ?: merged.firstOrNull()?.sessionId,
                sessions = merged,
            )
        }
    }

    suspend fun loadThreadsTerminals(
        workspace: WorkspaceSnapshot,
        connectedEnvironments: List<String>,
    ): CoreValueResult<List<ThreadsTerminalSummary>> {
        val byKey = LinkedHashMap<Pair<String, String>, ThreadsTerminalSummary>()
        for (live in terminalState.liveThreadsTerminalSummaries()) {
            byKey[live.environmentId to live.sessionId] = live
        }
        if (connectedEnvironments.isEmpty()) return CoreValueResult.Success(byKey.values.toList())
        val candidateThreads = workspace.threads
            .filter { it.environmentId in connectedEnvironments }
            .sortedByDescending { it.canOpenTerminal }
            .take(MAX_THREADS_TERMINAL_QUERIES)
        for (thread in candidateThreads) {
            val parsed = HostScopedThreadId.parse(thread.id, thread.environmentId)
            val rawTid = parsed.threadId.ifBlank { continue }
            val envId = parsed.environmentId.ifBlank { thread.environmentId }
            val (transportEnv, machineRef) = owner.resolveRoute(envId)
            val params = JSONObject().put("threadId", rawTid).apply { machineRef?.let { put("machine", it) } }
            val res = owner.performRpcCall(transportEnv, METHOD_TERMINAL_LIST, params, owner.freshCid())
            if (res is CoreValueResult.Success) {
                for (entry in parseThreadsTerminalEntries(res.value, envId, rawTid)) {
                    val liveExisting = byKey[envId to entry.sessionId]
                    byKey[envId to entry.sessionId] = if (liveExisting != null) {
                        entry.copy(
                            status = liveExisting.status,
                            needsYou = entry.needsYou || liveExisting.needsYou,
                            programState = liveExisting.programState ?: entry.programState,
                            programStateTitle = liveExisting.programStateTitle ?: entry.programStateTitle,
                            programStateMessage = liveExisting.programStateMessage ?: entry.programStateMessage,
                            hasRunningSubprocess = liveExisting.hasRunningSubprocess || entry.hasRunningSubprocess,
                        )
                    } else {
                        entry
                    }
                }
            }
        }
        return CoreValueResult.Success(byKey.values.toList())
    }

    suspend fun selectTerminalSession(
        sessionId: String,
        fallbackEnvironmentId: String? = null,
        fallbackThreadId: String? = null,
    ): CoreValueResult<TerminalSnapshot> {
        val existing = terminalState.getSession(sessionId)
        val targetEnv = existing?.environmentId?.ifBlank { null } ?: fallbackEnvironmentId?.ifBlank { null }
        val rawTid = existing?.threadId?.ifBlank { null }
            ?: fallbackThreadId?.let { HostScopedThreadId.parse(it).threadId }?.ifBlank { null }
        val cols = existing?.dimensions?.cols ?: DEFAULT_TERMINAL_COLS
        val rows = existing?.dimensions?.rows ?: DEFAULT_TERMINAL_ROWS
        for (otherId in activeTerminalSubs.keys.toList()) {
            if (otherId != sessionId) {
                val otherSession = terminalState.getSession(otherId)
                val sameThread = rawTid == null || otherSession == null ||
                    otherSession.threadId.isBlank() || otherSession.threadId == rawTid
                if (sameThread) unsubscribeTerminalSubscription(otherId)
            }
        }
        if (!subscribeTerminalSessionOnHost(sessionId, targetEnv, rawTid, cols, rows)) {
            return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
        }
        return CoreValueResult.Success(terminalState.snapshotForThread(targetEnv, rawTid, preferredActiveId = sessionId))
    }

    suspend fun createTerminalSession(
        threadId: String?,
        cwd: String?,
        title: String?,
        worktreePath: String? = null,
        terminalId: String? = null,
        cols: Int = DEFAULT_TERMINAL_COLS,
        rows: Int = DEFAULT_TERMINAL_ROWS,
        threadDetailWorktreePath: String? = null,
        activeSessionLocation: TerminalLocationLike? = null,
        shell: List<String>? = null,
    ): CoreValueResult<TerminalSessionItem> {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val rawTid = parsed?.threadId?.takeIf { it.isNotEmpty() }
            ?: return CoreValueResult.Failure("Thread ID is required for terminal_open.")
        val targetEnv = parsed.environmentId.ifBlank { null }
        val lookupEnv = targetEnv ?: runtime?.activeEnvironmentId?.ifBlank { null }
        val (transportEnv, machineRef) = owner.resolveRoute(targetEnv)
        val requestedTerminalId = terminalId.normalizedTerminalPathOrNull()
        val threadSessions = terminalState.snapshotForThread(lookupEnv, rawTid).sessions
        val terminalLocation = requestedTerminalId?.let { id ->
            threadSessions.firstOrNull { it.sessionId == id }?.toTerminalLocationOrNull()
        }
        val resolvedActiveSessionLocation = activeSessionLocation.normalizedOrNull()
        val meta = runtime?.let { findThreadMetadata(it.frames.threadsListMetadata.value, lookupEnv, rawTid) }
        val thread = runtime?.let { findThreadSummary(it.workspaceFlow.value.threads, lookupEnv, rawTid) }
        val projects = runtime?.frames?.allNewTaskProjects().orEmpty()
        val resolvedLocation = resolveTerminalOpenLocationForThread(
            explicitCwd = cwd,
            explicitWorktreePath = worktreePath,
            terminalLocation = terminalLocation,
            activeSessionLocation = resolvedActiveSessionLocation,
            meta = meta,
            thread = thread,
            projects = projects,
            targetEnvironmentId = lookupEnv,
            threadDetailWorktreePath = threadDetailWorktreePath,
            knownSessionsForThread = threadSessions,
        )
        val params = JSONObject().apply {
            put("threadId", rawTid)
            requestedTerminalId?.let { put("terminalId", it) }
            put("cols", cols.coerceIn(20, 500))
            put("rows", rows.coerceIn(5, 200))
            if (resolvedLocation.cwd.isNotBlank()) put("cwd", resolvedLocation.cwd)
            resolvedLocation.worktreePath?.takeIf { it.isNotBlank() }?.let { put("worktreePath", it) }
            val cleanShell = shell?.map { it.trim() }?.filter { it.isNotEmpty() }.orEmpty()
            if (cleanShell.isNotEmpty()) put("shell", JSONArray(cleanShell))
            machineRef?.let { put("machine", it) }
        }
        return owner.mapRpc(transportEnv, METHOD_TERMINAL_OPEN, params, cid = owner.freshCid()) { raw ->
            val created = parseTerminalSession(
                rawJson = raw,
                fallbackCwd = resolvedLocation.cwd.ifBlank { "~" },
                fallbackTitle = title ?: "Shell",
                fallbackWorktreePath = resolvedLocation.worktreePath,
            ).let { item ->
                item.copy(
                    environmentId = item.environmentId.ifBlank { lookupEnv.orEmpty() },
                    threadId = item.threadId.ifBlank { rawTid },
                )
            }
            terminalState.seedSession(lookupEnv.orEmpty(), created).also { seeded ->
                terminalsStore?.recordOpened(lookupEnv.orEmpty(), rawTid, seeded)
            }
        }
    }

    suspend fun sendTerminalInput(sessionId: String, input: String): CoreValueResult<TerminalSessionItem> {
        val ctx = resolveSessionContext(sessionId)
        for (chunk in chunkTerminalInputUtf16(input)) {
            if (chunk.isEmpty()) continue
            val frame = JSONObject().apply {
                put("type", METHOD_TERMINAL_INPUT)
                put("terminalId", sessionId)
                put("data", chunk)
                ctx.existing?.threadId?.takeIf { it.isNotBlank() }?.let { put("threadId", it) }
                ctx.machineRef?.let { put("machine", it) }
            }
            if (!sendFireAndForget(ctx.transportEnv, frame)) {
                return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
            }
        }
        val preserved = ctx.existing ?: TerminalSessionItem(
            sessionId = sessionId,
            environmentId = ctx.targetEnv.orEmpty(),
            threadId = "",
            cwd = "~",
            status = TerminalStatus.RUNNING,
            metadata = TerminalMetadata(title = sessionId, scrollbackLines = 0),
        )
        return CoreValueResult.Success(preserved)
    }

    suspend fun resizeTerminalSession(
        sessionId: String,
        cols: Int,
        rows: Int,
        threadId: String? = null,
    ): CoreValueResult<TerminalDimensions> {
        val clampedCols = cols.coerceIn(20, 500)
        val clampedRows = rows.coerceIn(5, 200)
        val existing = terminalState.getSession(sessionId)
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val targetEnv = existing?.environmentId?.ifBlank { null } ?: parsed?.environmentId?.ifBlank { null }
        val rawTid = existing?.threadId?.ifBlank { null } ?: parsed?.threadId?.ifBlank { null }
        val (transportEnv, machineRef) = owner.resolveRoute(targetEnv)
        val frame = JSONObject().apply {
            put("type", METHOD_TERMINAL_RESIZE)
            put("terminalId", sessionId)
            put("cols", clampedCols)
            put("rows", clampedRows)
            rawTid?.let { put("threadId", it) }
            machineRef?.let { put("machine", it) }
        }
        if (!sendFireAndForget(transportEnv, frame)) {
            return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
        }
        terminalState.updateDimensions(sessionId, clampedCols, clampedRows)
        return CoreValueResult.Success(TerminalDimensions(cols = clampedCols, rows = clampedRows))
    }

    suspend fun clearTerminalScrollback(sessionId: String): CoreValueResult<TerminalSessionItem> {
        val ctx = resolveSessionContext(sessionId)
        val params = JSONObject().apply {
            put("terminalId", sessionId)
            ctx.existing?.threadId?.takeIf { it.isNotBlank() }?.let { put("threadId", it) }
            ctx.machineRef?.let { put("machine", it) }
        }
        return owner.mapRpc(ctx.transportEnv, METHOD_TERMINAL_CLEAR, params, cid = owner.freshCid()) { raw ->
            terminalState.clearScrollback(sessionId)
                ?: parseTerminalSession(
                    rawJson = raw,
                    fallbackCwd = ctx.existing?.cwd ?: "~",
                    fallbackTitle = ctx.existing?.metadata?.title ?: sessionId,
                    fallbackWorktreePath = ctx.existing?.worktreePath,
                )
        }
    }

    suspend fun reconnectTerminalSession(sessionId: String): CoreValueResult<TerminalSessionItem> {
        val ctx = resolveSessionContext(sessionId)
        val cols = ctx.existing?.dimensions?.cols ?: DEFAULT_TERMINAL_COLS
        val rows = ctx.existing?.dimensions?.rows ?: DEFAULT_TERMINAL_ROWS
        val params = JSONObject().apply {
            put("terminalId", sessionId)
            put("cols", cols)
            put("rows", rows)
            ctx.existing?.threadId?.takeIf { it.isNotBlank() }?.let { put("threadId", it) }
            ctx.machineRef?.let { put("machine", it) }
        }
        return owner.mapRpc(ctx.transportEnv, METHOD_TERMINAL_RESTART, params, cid = owner.freshCid()) { raw ->
            unsubscribeTerminalSubscription(sessionId)
            val restarted = parseTerminalSession(
                rawJson = raw,
                fallbackCwd = ctx.existing?.cwd ?: "~",
                fallbackTitle = ctx.existing?.metadata?.title ?: sessionId,
                fallbackWorktreePath = ctx.existing?.worktreePath,
            )
            val seeded = restarted.copy(
                environmentId = restarted.environmentId.ifBlank { ctx.targetEnv.orEmpty() },
                threadId = restarted.threadId.ifBlank { ctx.existing?.threadId.orEmpty() },
                dimensions = ctx.existing?.dimensions ?: restarted.dimensions,
                reconnectGeneration = (ctx.existing?.reconnectGeneration ?: 1L) + 1L,
            )
            if (seeded.sessionId != sessionId) {
                terminalState.removeSession(sessionId)
                terminalsStore?.recordClosed(ctx.targetEnv, sessionId)
            }
            terminalState.seedSession(ctx.targetEnv.orEmpty(), seeded).also { item ->
                terminalsStore?.recordOpened(item.environmentId, item.threadId, item)
            }
        }
    }

    suspend fun closeTerminalSession(sessionId: String): CoreValueResult<TerminalSnapshot> {
        val ctx = resolveSessionContext(sessionId)
        val params = JSONObject().apply {
            put("terminalId", sessionId)
            ctx.existing?.threadId?.takeIf { it.isNotBlank() }?.let { put("threadId", it) }
            ctx.machineRef?.let { put("machine", it) }
        }
        return owner.mapRpc(ctx.transportEnv, METHOD_TERMINAL_CLOSE, params, cid = owner.freshCid()) {
            unsubscribeTerminalSubscription(sessionId)
            terminalState.removeSession(sessionId)
            terminalsStore?.recordClosed(ctx.targetEnv, sessionId)
            terminalState.snapshotForThread(ctx.targetEnv, ctx.existing?.threadId)
        }
    }

    private fun parseThreadsTerminalEntries(
        rawJson: String,
        environmentId: String,
        fallbackThreadId: String,
    ): List<ThreadsTerminalSummary> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        val arr = root.optJSONArray("terminals") ?: root.optJSONArray("sessions") ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val t = arr.optJSONObject(i) ?: continue
                val sid = t.optString("terminalId", t.optString("id", "")).trim()
                if (sid.isEmpty()) continue
                val status = when (t.optString("status", "running").lowercase()) {
                    "starting" -> TerminalStatus.STARTING
                    "reconnecting" -> TerminalStatus.RECONNECTING
                    "exited" -> TerminalStatus.EXITED
                    "closed" -> TerminalStatus.CLOSED
                    "error", "disconnected" -> TerminalStatus.ERROR
                    else -> TerminalStatus.RUNNING
                }
                val psObj = t.optJSONObject("programState")
                val psState = psObj?.optString("state", psObj.optString("kind", ""))?.trim()?.ifEmpty { null }
                    ?: t.optString("programState", "").trim().ifEmpty { null }
                val psTitle = psObj?.optString("title", "")?.trim()?.ifEmpty { null }
                    ?: t.optString("programStateTitle", "").trim().ifEmpty { null }
                val psMessage = psObj?.optString("message", "")?.trim()?.ifEmpty { null }
                    ?: t.optString("programStateMessage", "").trim().ifEmpty { null }
                val needsYou = t.optBoolean("needsYou", psObj?.optBoolean("needsYou", false) == true) ||
                    psState == "blocked" || psState == "waiting_for_input"
                val hasSub = t.optBoolean(
                    "hasRunningSubprocess",
                    psObj?.optBoolean("hasRunningSubprocess", status == TerminalStatus.RUNNING) == true,
                )
                add(
                    ThreadsTerminalSummary(
                        sessionId = sid,
                        environmentId = t.optString("environmentId", "").ifBlank { environmentId },
                        threadId = t.optString("threadId", "").ifBlank { fallbackThreadId },
                        title = t.optString("title", "Shell").ifBlank { "Shell" },
                        cwd = t.optString("cwd", "~").ifBlank { "~" },
                        status = status,
                        needsYou = needsYou,
                        programState = psState,
                        hasRunningSubprocess = hasSub,
                        programStateTitle = psTitle,
                        programStateMessage = psMessage,
                    ),
                )
            }
        }
    }

    companion object {
        internal const val DEFAULT_TERMINAL_COLS: Int = 80
        internal const val DEFAULT_TERMINAL_ROWS: Int = 24
        private const val MAX_THREADS_TERMINAL_QUERIES: Int = 12
    }
}
