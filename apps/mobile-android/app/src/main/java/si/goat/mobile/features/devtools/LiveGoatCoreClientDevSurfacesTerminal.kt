package si.goat.mobile.features.devtools

import si.goat.mobile.core.rpc.freshCid
import si.goat.mobile.core.copyWhileShared
import si.goat.mobile.features.devtools.terminal.TerminalStrings
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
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
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.TOPIC_SUBSCRIBE_TERMINAL
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces.Companion.chunkTerminalInputUtf16
import si.goat.mobile.features.devtools.terminal.TerminalKey
import si.goat.mobile.features.devtools.terminal.connectTerminalFrames
import si.goat.mobile.features.devtools.terminal.followTerminal
import si.goat.mobile.features.devtools.terminal.wire
import si.goat.mobile.features.threads.ThreadsTerminalSummary
import si.goat.mobile.features.threads.list.decodeRemoteMachineThreadId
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

    /** One terminal, and the connection that reaches its computer. */
    private class Target(
        val key: TerminalKey,
        val existing: TerminalSessionItem?,
        val transportEnv: String?,
        val machineRef: JSONObject?,
    ) {
        val environmentId: String? get() = key.environmentId.ifBlank { null }
        val rawThreadId: String? get() = existing?.threadId?.ifBlank { null }
    }

    private val activeTerminalSubs = ConcurrentHashMap<TerminalKey, ActiveTerminalSub>()

    init {
        runtime?.let {
            terminalState.resumeFor = it.frames::terminalResumeFor
            terminalState.connectionTo = { environmentId -> it.attachedSockets[environmentId]?.socketId.orEmpty() }
            it.connectTerminalFrames(terminalState)
        }
        // Unconfined runs on the frame's own thread, before that connection reads its next frame.
        runtime?.scope?.launch(Dispatchers.Unconfined) {
            runtime.frames.lastRoutedHostFrame.collect { frame ->
                if (frame?.wireType == "phone_hello") {
                    runCatching { JSONObject(frame.rawJson) }.getOrNull()?.let(terminalState::acceptHello)
                }
            }
        }
    }

    /** Null for a bare id that more than one computer uses: a request must not guess which one is meant. */
    private fun resolveTarget(sessionId: String, environmentId: String? = null): Target? {
        val named = TerminalKey.parse(sessionId) ?: environmentId?.ifBlank { null }?.let { TerminalKey(it, sessionId) }
        if (named == null && terminalState.isAmbiguous(sessionId)) return null
        val existing = terminalState.getSession(named?.address ?: sessionId)
        val key = named ?: TerminalKey(existing?.environmentId.orEmpty(), sessionId)
        val (transportEnv, machineRef) = owner.resolveRoute(key.environmentId.ifBlank { null })
        return Target(key, existing, transportEnv, machineRef)
    }

    private fun unsubscribeTerminalSubscription(key: TerminalKey) {
        val existing = activeTerminalSubs.remove(key) ?: return
        terminalState.routes.release(key, existing.subId)
        val unsub = unsubscribeTopic
        if (unsub != null) unsub(existing.environmentId, existing.subId)
        else runtime?.unsubscribeOnHost(existing.environmentId, existing.subId)
    }

    private fun subscribeTerminalSessionOnHost(target: Target, rawThreadId: String?): Boolean {
        val key = target.key
        unsubscribeTerminalSubscription(key)
        val params = JSONObject().apply {
            put("terminalId", key.terminalId)
            put("cols", (target.existing?.dimensions?.cols ?: DEFAULT_TERMINAL_COLS).coerceIn(20, 500))
            put("rows", (target.existing?.dimensions?.rows ?: DEFAULT_TERMINAL_ROWS).coerceIn(5, 200))
            put("resizeNotifications", true)
            rawThreadId?.takeIf { it.isNotBlank() }?.let { put("threadId", it) }
            target.machineRef?.let { put("machine", it) }
        }
        val subId = if (runtime != null) {
            runtime.followTerminal(key, target.transportEnv, params)
        } else {
            terminalState.resumePosition(key.address)?.let { params.put("after", it.wire()) }
            terminalState.routes.follow(key, target.transportEnv.orEmpty())
            val withId = subscribeTopicWithId
            when {
                withId != null -> withId(key.scopeId, target.transportEnv, TOPIC_SUBSCRIBE_TERMINAL, params)
                subscribeTopic(key.scopeId, target.transportEnv, TOPIC_SUBSCRIBE_TERMINAL, params) -> key.scopeId
                else -> null
            }.also { if (it != null) terminalState.routes.bind(key, it) else terminalState.routes.release(key, null) }
        } ?: return false
        activeTerminalSubs[key] = ActiveTerminalSub(target.transportEnv, subId)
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
        val askedAt = terminalState.closures.now()
        return owner.mapRpc(transportEnv, METHOD_TERMINAL_LIST, params, cid = freshCid()) { raw ->
            val snapshot = parseTerminalSnapshot(raw)
            val normalized = snapshot.sessions.map { session ->
                session.copy(
                    environmentId = session.environmentId.ifBlank { targetEnv.orEmpty() },
                    threadId = session.threadId.ifBlank { rawTid },
                )
            }.filterNot { terminalState.closures.outdates(TerminalKey(it.environmentId, it.sessionId), askedAt) }
            terminalState.seedSessions(targetEnv.orEmpty(), normalized)
            terminalState.forgetEndedSessions(targetEnv.orEmpty(), rawTid, normalized.mapTo(mutableSetOf()) { it.sessionId })
            val merged = normalized.map { terminalState.getSession(TerminalKey(it.environmentId, it.sessionId).address) ?: it }
            terminalsStore?.recordListedForThread(targetEnv.orEmpty(), rawTid, merged, askedAt)
            snapshot.copy(
                activeSessionId = snapshot.activeSessionId?.takeIf { id -> merged.any { it.sessionId == id } } ?: merged.firstOrNull()?.sessionId,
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
            val res = owner.performRpcCall(transportEnv, METHOD_TERMINAL_LIST, params, freshCid())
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
        val target = resolveTarget(sessionId, fallbackEnvironmentId) ?: return unknownTerminal()
        val rawTid = target.rawThreadId ?: fallbackThreadId?.let { HostScopedThreadId.parse(it).threadId }?.ifBlank { null }
        for (other in activeTerminalSubs.keys.copyWhileShared()) {
            if (other == target.key || other.environmentId != target.key.environmentId) continue
            val otherThread = terminalState.getSession(other.address)?.threadId.orEmpty()
            if (rawTid == null || otherThread.isBlank() || otherThread == rawTid) unsubscribeTerminalSubscription(other)
        }
        if (!subscribeTerminalSessionOnHost(target, rawTid)) {
            return CoreValueResult.Failure(TerminalStrings.notConnected, isUnavailable = true)
        }
        return CoreValueResult.Success(terminalState.snapshotForThread(target.environmentId, rawTid, preferredActiveId = target.key.terminalId))
    }

    private fun unknownTerminal() = CoreValueResult.Failure(TerminalStrings.gone)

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
        val requestedTerminalId = terminalId.normalizedTerminalPathOrNull()?.let(TerminalKey::rawId)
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
            val cleanShell = shell?.filter { it.isNotBlank() }.orEmpty()
            if (cleanShell.isNotEmpty()) put("shell", JSONArray(cleanShell))
            machineRef?.let { put("machine", it) }
        }
        return owner.mapRpc(transportEnv, METHOD_TERMINAL_OPEN, params, cid = freshCid()) { raw ->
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
        val target = resolveTarget(sessionId) ?: return unknownTerminal()
        for (chunk in chunkTerminalInputUtf16(input)) {
            if (chunk.isEmpty()) continue
            val frame = terminalParams(target).put("type", METHOD_TERMINAL_INPUT).put("data", chunk)
            if (!sendFireAndForget(target.transportEnv, frame)) {
                return CoreValueResult.Failure(TerminalStrings.notConnected, isUnavailable = true)
            }
        }
        val preserved = target.existing ?: TerminalSessionItem(
            sessionId = target.key.terminalId,
            environmentId = target.key.environmentId,
            threadId = "",
            cwd = "~",
            status = TerminalStatus.RUNNING,
            metadata = TerminalMetadata(title = target.key.terminalId, scrollbackLines = 0),
        )
        return CoreValueResult.Success(preserved)
    }

    private fun terminalParams(target: Target) = JSONObject().apply {
        put("terminalId", target.key.terminalId)
        target.rawThreadId?.let { put("threadId", it) }
        target.machineRef?.let { put("machine", it) }
    }

    suspend fun resizeTerminalSession(
        sessionId: String,
        cols: Int,
        rows: Int,
        threadId: String? = null,
    ): CoreValueResult<TerminalDimensions> {
        val grid = TerminalDimensions(cols = cols.coerceIn(20, 500), rows = rows.coerceIn(5, 200))
        val thread = threadId?.let { HostScopedThreadId.parse(it) }
        val target = resolveTarget(sessionId, thread?.environmentId) ?: return unknownTerminal()
        val frame = terminalParams(target).put("type", METHOD_TERMINAL_RESIZE).put("cols", grid.cols).put("rows", grid.rows)
        if (target.rawThreadId == null) thread?.threadId?.ifBlank { null }?.let { frame.put("threadId", it) }
        if (!sendFireAndForget(target.transportEnv, frame)) {
            return CoreValueResult.Failure(TerminalStrings.notConnected, isUnavailable = true)
        }
        terminalState.updateDimensions(target.key.address, grid.cols, grid.rows)
        return CoreValueResult.Success(grid)
    }

    suspend fun clearTerminalScrollback(sessionId: String): CoreValueResult<TerminalSessionItem> {
        val target = resolveTarget(sessionId) ?: return unknownTerminal()
        return owner.mapRpc(target.transportEnv, METHOD_TERMINAL_CLEAR, terminalParams(target), cid = freshCid()) { raw ->
            terminalState.clearScrollback(target.key.address)
                ?: parseTerminalSession(
                    rawJson = raw,
                    fallbackCwd = target.existing?.cwd ?: "~",
                    fallbackTitle = target.existing?.metadata?.title ?: target.key.terminalId,
                    fallbackWorktreePath = target.existing?.worktreePath,
                )
        }
    }

    /**
     * Reattaches to the same shell. This never sends terminal_restart, which kills the shell and erases its history
     * (RN ThreadTerminalRouteScreen.tsx:483 reconnects the same PTY). The caller subscribes again afterwards, from where
     * the output on this phone ends.
     */
    suspend fun reconnectTerminalSession(sessionId: String): CoreValueResult<TerminalSessionItem> {
        val target = resolveTarget(sessionId) ?: return unknownTerminal()
        val item = terminalState.markReconnecting(target.key.address) ?: return unknownTerminal()
        unsubscribeTerminalSubscription(target.key)
        return CoreValueResult.Success(item)
    }

    suspend fun closeTerminalSession(sessionId: String): CoreValueResult<TerminalSnapshot> {
        val target = resolveTarget(sessionId) ?: return unknownTerminal()
        val environmentId = target.environmentId ?: return unknownTerminal()
        val threadId = target.rawThreadId ?: terminalsStore?.threadOf(environmentId, target.key.terminalId) ?: return unknownTerminal()
        return closeTerminal(environmentId, threadId, target.key.terminalId)
    }

    /**
     * Closes exactly this terminal. Every computer numbers its own terminals, so nothing is sent while its computer or its
     * thread is unknown, and no other computer ever takes its place. A direct host does not check the thread, a relay does.
     */
    suspend fun closeTerminal(environmentId: String, threadId: String, terminalId: String): CoreValueResult<TerminalSnapshot> {
        val relayed = decodeRemoteMachineThreadId(threadId)
        val rawTid = relayed?.second ?: HostScopedThreadId.parse(threadId).threadId
        val key = TerminalKey((relayed?.first ?: environmentId).trim(), TerminalKey.rawId(terminalId).trim())
        if (key.environmentId.isEmpty() || key.terminalId.isEmpty() || rawTid.isBlank()) return unknownTerminal()
        val (transportEnv, machineRef) = owner.resolveRoute(key.environmentId)
        val reachable = !transportEnv.isNullOrBlank() && (runtime == null || runtime.attachedSockets.containsKey(transportEnv))
        if (!reachable) return CoreValueResult.Failure(TerminalStrings.notConnected, isUnavailable = true)
        val closures = terminalState.closures
        if (!closures.begin(key)) return CoreValueResult.Failure(TerminalStrings.failed, errorCode = CLOSE_UNDER_WAY)
        terminalsStore?.refreshClosures()
        val target = JSONObject().put("threadId", rawTid).apply { machineRef?.let { put("machine", it) } }
        var closed = false
        try {
            val params = JSONObject(target.toString()).put("terminalId", key.terminalId)
            val result = owner.performRpcCall(transportEnv, METHOD_TERMINAL_CLOSE, params, freshCid())
            if (result is CoreValueResult.Failure && (result.isUnavailable || !isGone(transportEnv, target, key.terminalId))) return result
            closures.confirm(key)
            closed = true
            unsubscribeTerminalSubscription(key)
            terminalState.removeSession(key.address)
            terminalsStore?.recordClosed(key.environmentId, key.terminalId)
            return CoreValueResult.Success(terminalState.snapshotForThread(key.environmentId, rawTid))
        } finally {
            if (!closed) {
                closures.cancel(key)
                terminalsStore?.refreshClosures()
            }
        }
    }

    /** A relayed computer refuses to close a terminal that is already gone (remote_panel/validate.rs). Its list tells. */
    private suspend fun isGone(transportEnv: String?, thread: JSONObject, terminalId: String): Boolean {
        val answer = owner.performRpcCall(transportEnv, METHOD_TERMINAL_LIST, thread, freshCid()) as? CoreValueResult.Success ?: return false
        return hasTerminalList(answer.value) && parseTerminalSnapshot(answer.value).sessions.none { it.sessionId == terminalId }
    }

    private fun hasTerminalList(rawJson: String): Boolean =
        runCatching { JSONObject(rawJson) }.getOrNull()?.let { it.optJSONArray("terminals") ?: it.optJSONArray("sessions") } != null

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
        internal const val CLOSE_UNDER_WAY: String = "close_under_way"
    }
}
