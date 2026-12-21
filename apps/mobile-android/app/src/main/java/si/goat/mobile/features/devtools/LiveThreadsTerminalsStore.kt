package si.goat.mobile.features.devtools

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.threads.ThreadsTerminalClient
import si.goat.mobile.features.threads.ThreadsTerminalSummary

/**
 * Live across-environment terminal roster for [LiveGoatCoreClient] & [ThreadsViewModel],
 * matching `packages/client-runtime/src/goat2/terminalMethods.ts` (`terminal_list`, `terminal_open`,
 * `terminal_close`, `terminal_restart`) and `crates/goat2-contracts/src/terminal.rs`
 * (`terminal_status`, `terminal_exited`).
 */
internal class LiveThreadsTerminalsStore(
    private val runtime: LiveGoatCoreClientRuntime,
) : ThreadsTerminalClient {

    private val lock = Any()
    private val terminalsByKey = LinkedHashMap<String, ThreadsTerminalSummary>()
    private val _terminals = MutableStateFlow<List<ThreadsTerminalSummary>>(emptyList())
    private val scanInFlight = AtomicBoolean(false)
    private val lastScanAtMs = AtomicLong(Long.MIN_VALUE)
    private val lastSnapshotPushAtMsByEnv = java.util.concurrent.ConcurrentHashMap<String, Long>()
    private val coldStartScannedEnvs = java.util.concurrent.ConcurrentHashMap.newKeySet<String>()
    private val coldStartQueueLock = Any()
    private val pendingColdStartEnvs = ArrayDeque<String>()
    private val coldStartWorkerRunning = AtomicBoolean(false)

    override val threadsTerminals: StateFlow<List<ThreadsTerminalSummary>> = _terminals.asStateFlow()

    private fun key(environmentId: String, sessionId: String): String = "$environmentId::$sessionId"

    private fun publishLocked() {
        _terminals.value = terminalsByKey.values.toList()
    }

    fun onEnvironmentDisconnected(environmentId: String) {
        if (environmentId.isNotBlank()) {
            coldStartScannedEnvs.remove(environmentId)
            synchronized(coldStartQueueLock) { pendingColdStartEnvs.remove(environmentId) }
        }
    }

    fun clearEnvironment(environmentId: String) {
        lastSnapshotPushAtMsByEnv.remove(environmentId)
        coldStartScannedEnvs.remove(environmentId)
        synchronized(coldStartQueueLock) { pendingColdStartEnvs.remove(environmentId) }
        synchronized(lock) {
            if (terminalsByKey.entries.removeAll { it.value.environmentId == environmentId }) {
                publishLocked()
            }
        }
    }

    /**
     * Enqueues a single bounded cold-start terminal scan per connect epoch for [environmentId]
     * once initial cards catch up. Drains environments sequentially on one worker so Host 1's
     * scan or 15s manual-refresh cooldown never starves Hosts 2..20 (P1-5).
     */
    fun onCardsCaughtUp(environmentId: String) {
        if (environmentId.isBlank() || environmentId in coldStartScannedEnvs) return
        val hasCandidate = runtime.workspaceFlow.value.threads.any { thread ->
            thread.canOpenTerminal && !thread.isArchived && thread.environmentId == environmentId
        }
        if (!hasCandidate) return
        synchronized(coldStartQueueLock) {
            if (environmentId !in pendingColdStartEnvs) pendingColdStartEnvs.addLast(environmentId)
        }
        startColdStartWorkerIfNeeded()
    }

    private fun startColdStartWorkerIfNeeded() {
        if (!coldStartWorkerRunning.compareAndSet(false, true)) return
        runtime.scope.launch {
            try {
                while (true) {
                    val nextEnv = synchronized(coldStartQueueLock) {
                        if (pendingColdStartEnvs.isEmpty()) null else pendingColdStartEnvs.removeFirst()
                    } ?: break
                    if (nextEnv in coldStartScannedEnvs || !runtime.isConnected(nextEnv)) continue
                    scanEnvironmentColdStart(nextEnv)
                }
            } finally {
                coldStartWorkerRunning.set(false)
                val hasMore = synchronized(coldStartQueueLock) { pendingColdStartEnvs.isNotEmpty() }
                if (hasMore) startColdStartWorkerIfNeeded()
            }
        }
    }

    private suspend fun scanEnvironmentColdStart(environmentId: String) {
        mergeLiveTerminalFrameSummaries()
        val scanNowMs = runtime.clockMs()
        val pushedAt = lastSnapshotPushAtMsByEnv[environmentId]
        if (pushedAt != null && (scanNowMs - pushedAt) < SCAN_COOLDOWN_MS) {
            coldStartScannedEnvs.add(environmentId)
            return
        }
        val candidateThreads = runtime.workspaceFlow.value.threads
            .filter { thread ->
                thread.environmentId == environmentId &&
                    thread.canOpenTerminal &&
                    !thread.isArchived &&
                    runtime.isConnected(thread.environmentId)
            }
            .sortedByDescending { it.updatedEpochMs }
            .take(MAX_THREADS_TO_POLL)
        if (candidateThreads.isEmpty()) return
        for (thread in candidateThreads) {
            val parsed = HostScopedThreadId.parse(thread.id, thread.environmentId)
            val envId = parsed.environmentId.ifBlank { thread.environmentId }
            val rawTid = parsed.threadId
            if (envId.isBlank() || rawTid.isBlank()) continue
            val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(envId)
            if (transportEnv.isNullOrBlank()) continue
            val params = JSONObject().put("threadId", rawTid).apply {
                machineRef?.let { put("machine", it) }
            }
            val res = runtime.performCanonicalRpc(
                explicitEnvironmentId = transportEnv,
                method = LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_LIST,
                params = params,
                clientRequestId = "crq-${UUID.randomUUID()}",
            )
            if (res is CoreValueResult.Success) {
                recordListedJsonForThread(envId, rawTid, res.value)
            }
        }
        coldStartScannedEnvs.add(environmentId)
        mergeLiveTerminalFrameSummaries()
    }

    fun recordOpened(environmentId: String, rawThreadId: String, item: TerminalSessionItem) {
        val envId = item.environmentId.ifBlank { environmentId }.ifBlank { runtime.activeEnvironmentId.orEmpty() }
        if (envId.isBlank() || item.sessionId.isBlank()) return
        val tid = item.threadId.ifBlank { rawThreadId }
        val summary = ThreadsTerminalSummary(
            sessionId = item.sessionId,
            environmentId = envId,
            threadId = tid,
            title = item.metadata.title.ifBlank { "Shell" },
            cwd = item.cwd.ifBlank { "~" },
            status = item.status,
            hasRunningSubprocess = item.status == TerminalStatus.RUNNING,
        )
        synchronized(lock) {
            terminalsByKey[key(envId, summary.sessionId)] = summary
            publishLocked()
        }
    }

    fun recordClosed(environmentId: String?, sessionId: String) {
        if (sessionId.isBlank()) return
        synchronized(lock) {
            val removed = if (!environmentId.isNullOrBlank()) {
                terminalsByKey.remove(key(environmentId, sessionId)) != null
            } else {
                terminalsByKey.entries.removeAll { it.value.sessionId == sessionId }
            }
            if (removed) publishLocked()
        }
    }

    fun recordListedForThread(environmentId: String, rawThreadId: String, sessions: List<TerminalSessionItem>) {
        val envId = environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
        if (envId.isBlank()) return
        val incomingIds = sessions.mapTo(HashSet()) { it.sessionId }
        synchronized(lock) {
            terminalsByKey.entries.removeAll { (_, existing) ->
                existing.environmentId == envId &&
                    (existing.threadId == rawThreadId || HostScopedThreadId.parse(existing.threadId, envId).threadId == rawThreadId) &&
                    existing.sessionId !in incomingIds
            }
            for (item in sessions) {
                val tid = item.threadId.ifBlank { rawThreadId }
                val existing = terminalsByKey[key(envId, item.sessionId)]
                terminalsByKey[key(envId, item.sessionId)] = ThreadsTerminalSummary(
                    sessionId = item.sessionId,
                    environmentId = envId,
                    threadId = tid,
                    title = item.metadata.title.ifBlank { existing?.title ?: "Shell" },
                    cwd = item.cwd.ifBlank { existing?.cwd ?: "~" },
                    status = item.status,
                    needsYou = if (item.status == TerminalStatus.RUNNING) existing?.needsYou == true else false,
                    programState = if (item.status == TerminalStatus.RUNNING) existing?.programState else null,
                    hasRunningSubprocess = item.status == TerminalStatus.RUNNING && (existing?.hasRunningSubprocess ?: true),
                    programStateTitle = existing?.programStateTitle,
                    programStateMessage = existing?.programStateMessage,
                )
            }
            publishLocked()
        }
    }

    fun handleInboundTerminalFrame(environmentId: String, root: JSONObject) {
        when (root.optNonNullString("type")) {
            "terminal_status" -> {
                val tid = root.optNonNullString("terminalId") ?: return
                val wireStatus = parseTerminalStatus(root)
                val programObj = root.optJSONObject("programState")
                val programState = programObj?.optNonNullString("state")?.lowercase()
                val blockedKind = programObj?.optNonNullString("blockedKind")?.lowercase()
                val needsYou = wireStatus == TerminalStatus.RUNNING && (programState == "blocked" || blockedKind != null)
                val progTitle = programObj?.optNonNullString("title")
                val progMsg = programObj?.optNonNullString("message")
                synchronized(lock) {
                    val k = key(environmentId, tid)
                    val existing = terminalsByKey[k]
                    val threadId = root.optNonNullString("threadId") ?: existing?.threadId.orEmpty()
                    terminalsByKey[k] = ThreadsTerminalSummary(
                        sessionId = tid,
                        environmentId = environmentId,
                        threadId = threadId,
                        title = existing?.title ?: progTitle ?: "Shell",
                        cwd = existing?.cwd ?: "~",
                        status = wireStatus,
                        needsYou = needsYou,
                        programState = programState,
                        hasRunningSubprocess = wireStatus == TerminalStatus.RUNNING && programState == "working",
                        programStateTitle = progTitle,
                        programStateMessage = progMsg,
                    )
                    publishLocked()
                }
            }

            "terminal_exited" -> {
                val tid = root.optNonNullString("terminalId") ?: return
                synchronized(lock) {
                    val k = key(environmentId, tid)
                    val existing = terminalsByKey[k]
                    if (existing != null) {
                        terminalsByKey[k] = existing.copy(
                            status = TerminalStatus.EXITED,
                            needsYou = false,
                            programState = null,
                            hasRunningSubprocess = false,
                        )
                        publishLocked()
                    }
                }
            }

            "terminal_closed", "terminal_removed" -> {
                val tid = root.optNonNullString("terminalId")
                if (tid != null) recordClosed(environmentId, tid)
            }

            "terminal_opened", "terminal_changed" -> {
                val obj = root.optJSONObject("terminal") ?: root
                val item = LiveGoatCoreClientDevParsers.parseTerminalSession(obj.toString(), "~", "Shell")
                if (item.sessionId.isNotBlank()) {
                    recordOpened(environmentId, item.threadId, item)
                }
            }

            "terminals", "terminals_snapshot" -> {
                val arr = root.optJSONArray("terminals") ?: JSONArray()
                lastSnapshotPushAtMsByEnv[environmentId] = runtime.clockMs()
                synchronized(lock) {
                    terminalsByKey.entries.removeAll { it.value.environmentId == environmentId }
                    for (i in 0 until arr.length()) {
                        val obj = arr.optJSONObject(i) ?: continue
                        val parsed = parseSummaryObject(environmentId, obj) ?: continue
                        terminalsByKey[key(environmentId, parsed.sessionId)] = parsed
                    }
                    publishLocked()
                }
            }
        }
    }

    override suspend fun loadThreadsTerminals(): CoreValueResult<List<ThreadsTerminalSummary>> {
        // P0 rpc_pending_requests (limit 256) guardrail:
        // Strictly single-flight, >=15s cooldown between scans, capped to <=12 targets total,
        // sequential (max concurrency <= 2), and never triggered on every cards_caught_up frame.
        mergeLiveTerminalFrameSummaries()
        val nowMs = runtime.clockMs()
        val last = lastScanAtMs.get()
        if (last != Long.MIN_VALUE && nowMs - last < SCAN_COOLDOWN_MS) {
            return CoreValueResult.Success(_terminals.value)
        }
        if (!scanInFlight.compareAndSet(false, true)) {
            return CoreValueResult.Success(_terminals.value)
        }
        try {
            val workspace = runtime.workspaceFlow.value
            val scanNowMs = runtime.clockMs()
            val candidateThreads = workspace.threads
                .filter { thread ->
                    thread.canOpenTerminal &&
                        !thread.isArchived &&
                        runtime.isConnected(thread.environmentId) &&
                        run {
                            val pushedAt = lastSnapshotPushAtMsByEnv[thread.environmentId]
                            pushedAt == null || (scanNowMs - pushedAt) >= SCAN_COOLDOWN_MS
                        }
                }
                .sortedByDescending { it.updatedEpochMs }
                .take(MAX_THREADS_TO_POLL)

            for (thread in candidateThreads) {
                val parsed = HostScopedThreadId.parse(thread.id, thread.environmentId)
                val envId = parsed.environmentId.ifBlank { thread.environmentId }
                val rawTid = parsed.threadId
                if (envId.isBlank() || rawTid.isBlank()) continue
                val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(envId)
                if (transportEnv.isNullOrBlank()) continue
                val params = JSONObject().put("threadId", rawTid).apply {
                    machineRef?.let { put("machine", it) }
                }
                val res = runtime.performCanonicalRpc(
                    explicitEnvironmentId = transportEnv,
                    method = LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_LIST,
                    params = params,
                    clientRequestId = "crq-${UUID.randomUUID()}",
                )
                if (res is CoreValueResult.Success) {
                    recordListedJsonForThread(envId, rawTid, res.value)
                }
                coldStartScannedEnvs.add(envId)
            }
            mergeLiveTerminalFrameSummaries()
            // Only arm the 15s scan cooldown when at least one candidate thread was actually polled;
            // an empty cold-start scan before cards arrive must never block discovery after cards_caught_up.
            if (candidateThreads.isNotEmpty()) {
                lastScanAtMs.set(runtime.clockMs())
            }
            return CoreValueResult.Success(_terminals.value)
        } finally {
            scanInFlight.set(false)
        }
    }

    private fun recordListedJsonForThread(environmentId: String, rawThreadId: String, rawJson: String) {
        val root = runCatching { JSONObject(rawJson) }.getOrNull()
        val arr = root?.optJSONArray("terminals") ?: root?.optJSONArray("sessions")
        if (arr == null) {
            val snap = LiveGoatCoreClientDevParsers.parseTerminalSnapshot(rawJson)
            recordListedForThread(environmentId, rawThreadId, snap.sessions)
            return
        }
        val parsed = ArrayList<ThreadsTerminalSummary>(arr.length())
        for (i in 0 until arr.length()) {
            val obj = arr.optJSONObject(i) ?: continue
            val item = parseSummaryObject(environmentId, obj) ?: continue
            parsed.add(
                if (item.threadId.isBlank()) item.copy(threadId = rawThreadId) else item,
            )
        }
        val incomingIds = parsed.mapTo(HashSet()) { it.sessionId }
        synchronized(lock) {
            terminalsByKey.entries.removeAll { (_, existing) ->
                existing.environmentId == environmentId &&
                    (existing.threadId == rawThreadId || HostScopedThreadId.parse(existing.threadId, environmentId).threadId == rawThreadId) &&
                    existing.sessionId !in incomingIds
            }
            for (summary in parsed) {
                val k = key(summary.environmentId, summary.sessionId)
                val existing = terminalsByKey[k]
                terminalsByKey[k] = if (existing != null) {
                    summary.copy(
                        needsYou = summary.needsYou || (summary.status == TerminalStatus.RUNNING && existing.needsYou),
                        programState = summary.programState ?: existing.programState,
                        programStateTitle = summary.programStateTitle ?: existing.programStateTitle,
                        programStateMessage = summary.programStateMessage ?: existing.programStateMessage,
                    )
                } else {
                    summary
                }
            }
            publishLocked()
        }
    }

    private fun mergeLiveTerminalFrameSummaries() {
        val liveSummaries = runtime.frames.terminalState.liveThreadsTerminalSummaries()
        if (liveSummaries.isEmpty()) return
        synchronized(lock) {
            for (live in liveSummaries) {
                if (live.environmentId.isBlank() || live.sessionId.isBlank()) continue
                val k = key(live.environmentId, live.sessionId)
                val existing = terminalsByKey[k]
                terminalsByKey[k] = if (existing != null) {
                    existing.copy(
                        status = live.status,
                        needsYou = existing.needsYou || live.needsYou,
                        programState = live.programState ?: existing.programState,
                        programStateTitle = live.programStateTitle ?: existing.programStateTitle,
                        programStateMessage = live.programStateMessage ?: existing.programStateMessage,
                        hasRunningSubprocess = live.hasRunningSubprocess || existing.hasRunningSubprocess,
                    )
                } else {
                    live
                }
            }
            publishLocked()
        }
    }

    private fun parseTerminalStatus(obj: JSONObject): TerminalStatus {
        val explicit = obj.optNonNullString("status")?.lowercase().orEmpty()
        return when (explicit) {
            "starting", "running" -> TerminalStatus.RUNNING
            "exited" -> TerminalStatus.EXITED
            "closed" -> TerminalStatus.CLOSED
            "error" -> TerminalStatus.ERROR
            else -> if (obj.has("live") && !obj.isNull("live") && !obj.optBoolean("live", true)) TerminalStatus.EXITED else TerminalStatus.RUNNING
        }
    }

    private fun parseSummaryObject(environmentId: String, obj: JSONObject): ThreadsTerminalSummary? {
        val tid = obj.optNonNullString("terminalId") ?: obj.optNonNullString("id") ?: return null
        val status = parseTerminalStatus(obj)
        val programObj = obj.optJSONObject("programState")
        val programState = programObj?.optNonNullString("state")?.lowercase()
            ?: if (programObj == null) obj.optNonNullString("programState")?.lowercase() else null
        val blockedKind = programObj?.optNonNullString("blockedKind")?.lowercase()
        val needsYou = status == TerminalStatus.RUNNING &&
            (obj.optBoolean("needsYou", false) || programState == "blocked" || blockedKind != null)
        return ThreadsTerminalSummary(
            sessionId = tid,
            environmentId = obj.optNonNullString("environmentId") ?: environmentId,
            threadId = obj.optNonNullString("threadId").orEmpty(),
            title = obj.optNonNullString("title") ?: "Shell",
            cwd = obj.optNonNullString("cwd") ?: "~",
            status = status,
            needsYou = needsYou,
            programState = programState,
            hasRunningSubprocess = status == TerminalStatus.RUNNING && (programState == "working" || obj.optBoolean("hasRunningSubprocess", true)),
            programStateTitle = programObj?.optNonNullString("title")
                ?: obj.optNonNullString("programStateTitle"),
            programStateMessage = programObj?.optNonNullString("message")
                ?: obj.optNonNullString("programStateMessage"),
        )
    }

    /** Android's [JSONObject.optString] turns [JSONObject.NULL] into literal `"null"`; avoid that trap. */
    private fun JSONObject.optNonNullString(key: String): String? {
        if (!has(key) || isNull(key)) return null
        val raw = opt(key) as? String ?: return null
        return raw.trim().takeIf { it.isNotEmpty() }
    }

    private companion object {
        const val MAX_THREADS_TO_POLL: Int = 12
        const val SCAN_COOLDOWN_MS: Long = 15_000L
    }
}
