package si.goat.mobile.features.devtools

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import si.goat.mobile.core.ffi.DirectWave19BinaryWsAndPushUniFfi
import si.goat.mobile.core.ffi.RustTerminalBinaryOutputFrame
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.terminal.TerminalClosures
import si.goat.mobile.features.devtools.terminal.TerminalKey
import si.goat.mobile.features.threads.ThreadsTerminalClient
import si.goat.mobile.features.threads.ThreadsTerminalSummary

/** Injectable zero-reflection hooks delegating to Wave 17-B/T1 Rust binary PTY exports. */
internal data class TerminalT1FfiHooks(
    val offerTerminalBinary: (Any?, String, String) -> Boolean = DirectWave19BinaryWsAndPushUniFfi::offerTerminalBinary,
    val offerCapabilities: (Any?, String, String, Boolean, Boolean, Boolean) -> Boolean = DirectWave19BinaryWsAndPushUniFfi::offerTransportCapabilities,
    val isGranted: (Any?, String) -> Boolean? = DirectWave19BinaryWsAndPushUniFfi::isTerminalBinaryGranted,
    val isBinaryFrame: (ByteArray) -> Boolean? = DirectWave19BinaryWsAndPushUniFfi::penIsTerminalBinaryFrame,
    val decodeBinaryFrame: (ByteArray) -> RustTerminalBinaryOutputFrame? = DirectWave19BinaryWsAndPushUniFfi::penDecodeTerminalBinaryFrame,
    val decodeJsonFallback: (String) -> RustTerminalBinaryOutputFrame? = DirectWave19BinaryWsAndPushUniFfi::penDecodeTerminalOutputJsonFallback,
    val encodeInputFrame: (String, String, String?, String?, String?) -> String? = DirectWave19BinaryWsAndPushUniFfi::penEncodeTerminalInputFrame,
    val sendInput: (Any?, String, String, String, String?, String?, String?) -> Boolean = DirectWave19BinaryWsAndPushUniFfi::sendTerminalInput,
)

/**
 * Live across-environment terminal roster + R-17B/T1 (`terminal_ws.binary/1`) PTY binary frame
 * negotiation, decoding, and input dispatch backing [LiveGoatCoreClient] & [ThreadsViewModel].
 */
internal class LiveThreadsTerminalsStore(
    private val runtime: LiveGoatCoreClientRuntime,
    private val t1Hooks: TerminalT1FfiHooks = TerminalT1FfiHooks(),
    private val rawPenTransportProvider: () -> Any? = { (runtime.bridge as? UniFFINativeClientBridge)?.penTransport },
) : ThreadsTerminalClient {

    private val lock = Any()
    private val terminalsByKey = LinkedHashMap<String, ThreadsTerminalSummary>()
    private val _terminals = MutableStateFlow<List<ThreadsTerminalSummary>>(emptyList())
    private val scanInFlight = AtomicBoolean(false)
    private val lastScanAtMs = AtomicLong(Long.MIN_VALUE)
    private val lastSnapshotPushAtMsByEnv = ConcurrentHashMap<String, Long>()
    private val coldStartScannedEnvs = ConcurrentHashMap.newKeySet<String>()
    private val t1OfferLock = Any()
    private val offeredT1SocketByEnv = HashMap<String, String>()
    private val coldStartQueueLock = Any()
    private val pendingColdStartEnvs = ArrayDeque<String>()
    private val coldStartWorkerRunning = AtomicBoolean(false)

    override val threadsTerminals: StateFlow<List<ThreadsTerminalSummary>> = _terminals.asStateFlow()

    private fun key(envId: String, sessionId: String): String = "$envId::$sessionId"
    private val closures: TerminalClosures get() = runtime.frames.terminalState.closures
    private fun publishLocked() {
        _terminals.value = terminalsByKey.values.filterNot { closures.isHidden(TerminalKey(it.environmentId, it.sessionId)) }
    }

    /** Shows the rows again after a close began or was given up. */
    fun refreshClosures() = synchronized(lock) { publishLocked() }

    /** The thread a listed terminal belongs to, also for one that was never opened here. */
    fun threadOf(environmentId: String, sessionId: String): String? =
        synchronized(lock) { terminalsByKey[key(environmentId, sessionId)]?.threadId?.ifBlank { null } }

    // ---- R-17B/T1 Binary PTY Negotiation, Decode & Input Dispatch ----

    fun negotiateTerminalBinary(environmentId: String, includeZstd: Boolean = true, includeSchemaBinary: Boolean = false): Boolean {
        val attached = runtime.resolveAttachedSocket(environmentId) ?: return false
        val rawPen = rawPenTransportProvider() ?: return false
        val envKey = attached.environmentId.ifBlank { environmentId }
        synchronized(t1OfferLock) {
            if (offeredT1SocketByEnv[envKey] == attached.socketId) return true
            val reqId = "term-t1-${attached.socketId}"
            val offered = if (!includeZstd && !includeSchemaBinary) {
                t1Hooks.offerTerminalBinary(rawPen, attached.socketId, reqId)
            } else {
                t1Hooks.offerCapabilities(rawPen, attached.socketId, reqId, includeZstd, includeSchemaBinary, true)
            }
            if (offered) offeredT1SocketByEnv[envKey] = attached.socketId
            return offered
        }
    }

    fun isTerminalBinaryGranted(environmentId: String): Boolean =
        runtime.resolveAttachedSocket(environmentId)?.let { t1Hooks.isGranted(rawPenTransportProvider(), it.socketId) == true } ?: false

    fun handleInboundTerminalBinaryFrame(environmentId: String, payload: ByteArray): RustTerminalBinaryOutputFrame? {
        if (t1Hooks.isBinaryFrame(payload) != true) return null
        return t1Hooks.decodeBinaryFrame(payload)?.also { deliverDecodedOutput(environmentId, it) }
    }

    fun handleInboundTerminalOutputJsonFallback(environmentId: String, rawJson: String): RustTerminalBinaryOutputFrame? =
        t1Hooks.decodeJsonFallback(rawJson)?.also { deliverDecodedOutput(environmentId, it) }

    fun sendTerminalInputT1(
        environmentId: String,
        terminalId: String,
        data: String,
        threadId: String? = null,
        machineNodeId: String? = null,
        machineName: String? = null,
    ): Boolean {
        if (terminalId.isBlank() || data.isEmpty()) return false
        val hasNode = machineNodeId != null
        val hasName = machineName != null
        if (hasNode != hasName) return false
        if (hasNode && (machineNodeId.isNullOrBlank() || machineName.isNullOrBlank())) return false
        val attached = runtime.resolveAttachedSocket(environmentId) ?: return false
        val rawPen = rawPenTransportProvider()
        if (rawPen != null) {
            return t1Hooks.sendInput(rawPen, attached.socketId, terminalId, data, threadId, machineNodeId, machineName)
        }
        val encoded = t1Hooks.encodeInputFrame(terminalId, data, threadId, machineNodeId, machineName) ?: JSONObject().apply {
            put("type", LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_INPUT); put("terminalId", terminalId); put("data", data)
            threadId?.takeIf { it.isNotBlank() }?.let { put("threadId", it) }
            if (hasNode) put("machine", JSONObject().put("nodeId", machineNodeId).put("name", machineName))
        }.toString()
        return runCatching { JSONObject(encoded) }.getOrNull()?.let { runtime.sendFireAndForgetFrame(attached.environmentId, it) } ?: false
    }

    private fun deliverDecodedOutput(environmentId: String, frame: RustTerminalBinaryOutputFrame) {
        runtime.frames.terminalState.handleTerminalOutput(
            environmentId,
            JSONObject().put("type", "terminal_output").put("subId", frame.subId).put("terminalId", frame.terminalId)
                .put("data", frame.data.toString(Charsets.UTF_8)).put("reset", frame.reset).put("gap", frame.gap)
                .put("cursor", JSONObject().put("epoch", frame.epoch).put("position", frame.position)),
        )
        mergeLiveTerminalFrameSummaries()
    }

    // ---- Environment & Cold-Start Roster Lifecycle ----

    fun onEnvironmentDisconnected(environmentId: String) {
        if (environmentId.isNotBlank()) {
            coldStartScannedEnvs.remove(environmentId)
            synchronized(t1OfferLock) { offeredT1SocketByEnv.remove(environmentId) }
            synchronized(coldStartQueueLock) { pendingColdStartEnvs.remove(environmentId) }
        }
    }

    fun clearEnvironment(environmentId: String) {
        lastSnapshotPushAtMsByEnv.remove(environmentId)
        onEnvironmentDisconnected(environmentId)
        synchronized(lock) { if (terminalsByKey.entries.removeAll { it.value.environmentId == environmentId }) publishLocked() }
    }

    fun onCardsCaughtUp(environmentId: String) {
        if (environmentId.isBlank() || environmentId in coldStartScannedEnvs) return
        if (runtime.workspaceFlow.value.threads.none { it.canOpenTerminal && !it.isArchived && it.environmentId == environmentId }) return
        synchronized(coldStartQueueLock) { if (environmentId !in pendingColdStartEnvs) pendingColdStartEnvs.addLast(environmentId) }
        startColdStartWorkerIfNeeded()
    }

    private fun startColdStartWorkerIfNeeded() {
        if (!coldStartWorkerRunning.compareAndSet(false, true)) return
        runtime.scope.launch {
            try {
                while (true) {
                    val nextEnv = synchronized(coldStartQueueLock) { pendingColdStartEnvs.removeFirstOrNull() } ?: break
                    if (nextEnv in coldStartScannedEnvs || !runtime.isConnected(nextEnv)) continue
                    scanEnvironmentColdStart(nextEnv)
                }
            } finally {
                coldStartWorkerRunning.set(false)
                if (synchronized(coldStartQueueLock) { pendingColdStartEnvs.isNotEmpty() }) startColdStartWorkerIfNeeded()
            }
        }
    }

    private suspend fun scanEnvironmentColdStart(environmentId: String) {
        mergeLiveTerminalFrameSummaries()
        val pushedAt = lastSnapshotPushAtMsByEnv[environmentId]
        if (pushedAt != null && (runtime.clockMs() - pushedAt) < SCAN_COOLDOWN_MS) { coldStartScannedEnvs.add(environmentId); return }
        val candidates = runtime.workspaceFlow.value.threads
            .filter { it.environmentId == environmentId && it.canOpenTerminal && !it.isArchived && runtime.isConnected(it.environmentId) }
            .sortedByDescending { it.updatedEpochMs }.take(MAX_THREADS_TO_POLL)
        if (candidates.isEmpty()) return
        negotiateTerminalBinary(environmentId)
        pollThreadsForTerminals(candidates)
        coldStartScannedEnvs.add(environmentId)
        mergeLiveTerminalFrameSummaries()
    }

    fun recordOpened(environmentId: String, rawThreadId: String, item: TerminalSessionItem) {
        val envId = item.environmentId.ifBlank { environmentId }.ifBlank { runtime.activeEnvironmentId.orEmpty() }
        if (envId.isBlank() || item.sessionId.isBlank()) return
        closures.reopened(TerminalKey(envId, item.sessionId))
        synchronized(lock) {
            terminalsByKey[key(envId, item.sessionId)] = ThreadsTerminalSummary(
                item.sessionId, envId, item.threadId.ifBlank { rawThreadId }, item.metadata.title.ifBlank { "Shell" },
                item.cwd.ifBlank { "~" }, item.status, hasRunningSubprocess = item.status == TerminalStatus.RUNNING,
            )
            publishLocked()
        }
    }

    fun recordClosed(environmentId: String?, sessionId: String) {
        if (sessionId.isBlank()) return
        synchronized(lock) {
            val removed = if (!environmentId.isNullOrBlank()) terminalsByKey.remove(key(environmentId, sessionId)) != null
            else terminalsByKey.entries.removeAll { it.value.sessionId == sessionId }
            if (removed) publishLocked()
        }
    }

    /** [askedAt] is the [TerminalClosures.now] of the moment the list was asked for. */
    fun recordListedForThread(environmentId: String, rawThreadId: String, sessions: List<TerminalSessionItem>, askedAt: Long = closures.now()) {
        val envId = environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }.ifBlank { return }
        replaceThreadSummariesLocked(
            envId, rawThreadId,
            sessions.map {
                ThreadsTerminalSummary(it.sessionId, envId, it.threadId.ifBlank { rawThreadId }, it.metadata.title.ifBlank { "Shell" }, it.cwd.ifBlank { "~" }, it.status, hasRunningSubprocess = it.status == TerminalStatus.RUNNING)
            },
            preserveExistingMeta = true,
            askedAt = askedAt,
        )
    }

    /** [transportEnvironmentId] carried the frame; the terminal can be on a computer behind it. */
    fun handleInboundTerminalFrame(transportEnvironmentId: String, root: JSONObject) {
        val environmentId = root.optNonNullString("terminalId")?.let { terminalId ->
            (runtime.frames.terminalState.routes.ownerOf(transportEnvironmentId, terminalId, root) ?: return).environmentId
        } ?: transportEnvironmentId
        val named = root.optNonNullString("terminalId") ?: root.optJSONObject("terminal")?.let { it.optNonNullString("terminalId") ?: it.optNonNullString("id") }
        if (named != null && closures.isClosed(TerminalKey(environmentId, named))) return
        when (root.optNonNullString("type")) {
            "terminal_status" -> {
                val parsed = parseSummaryObject(environmentId, root, statusFrame = true) ?: return
                synchronized(lock) {
                    val k = key(environmentId, parsed.sessionId); val prev = terminalsByKey[k]
                    terminalsByKey[k] = parsed.copy(
                        threadId = parsed.threadId.ifBlank { prev?.threadId.orEmpty() },
                        title = prev?.title ?: parsed.programStateTitle ?: "Shell",
                        cwd = prev?.cwd ?: "~",
                    )
                    publishLocked()
                }
            }
            "terminal_exited" -> root.optNonNullString("terminalId")?.let { tid ->
                synchronized(lock) {
                    val k = key(environmentId, tid)
                    terminalsByKey[k]?.let {
                        terminalsByKey[k] = it.copy(status = TerminalStatus.EXITED, needsYou = false, programState = null, hasRunningSubprocess = false)
                        publishLocked()
                    }
                }
            }
            "terminal_closed", "terminal_removed" -> root.optNonNullString("terminalId")?.let { recordClosed(environmentId, it) }
            "terminal_opened", "terminal_changed" -> {
                val item = LiveGoatCoreClientDevParsers.parseTerminalSession((root.optJSONObject("terminal") ?: root).toString(), "~", "Shell")
                if (item.sessionId.isNotBlank()) recordOpened(environmentId, item.threadId, item)
            }
            "terminals", "terminals_snapshot" -> {
                val arr = root.optJSONArray("terminals") ?: JSONArray()
                lastSnapshotPushAtMsByEnv[environmentId] = runtime.clockMs()
                synchronized(lock) {
                    terminalsByKey.entries.removeAll { it.value.environmentId == environmentId }
                    for (i in 0 until arr.length()) arr.optJSONObject(i)?.let { parseSummaryObject(environmentId, it) }
                        ?.takeUnless { closures.isClosed(TerminalKey(environmentId, it.sessionId)) }
                        ?.let { terminalsByKey[key(environmentId, it.sessionId)] = it }
                    publishLocked()
                }
            }
        }
    }

    override suspend fun loadThreadsTerminals(): CoreValueResult<List<ThreadsTerminalSummary>> {
        mergeLiveTerminalFrameSummaries()
        val nowMs = runtime.clockMs(); val last = lastScanAtMs.get()
        if (last != Long.MIN_VALUE && nowMs - last < SCAN_COOLDOWN_MS) return CoreValueResult.Success(_terminals.value)
        if (!scanInFlight.compareAndSet(false, true)) return CoreValueResult.Success(_terminals.value)
        try {
            val scanNowMs = runtime.clockMs()
            val candidates = runtime.workspaceFlow.value.threads
                .filter { t -> t.canOpenTerminal && !t.isArchived && runtime.isConnected(t.environmentId) && lastSnapshotPushAtMsByEnv[t.environmentId].let { it == null || (scanNowMs - it) >= SCAN_COOLDOWN_MS } }
                .sortedByDescending { it.updatedEpochMs }.take(MAX_THREADS_TO_POLL)
            pollThreadsForTerminals(candidates, markColdStartScanned = true)
            mergeLiveTerminalFrameSummaries()
            if (candidates.isNotEmpty()) lastScanAtMs.set(runtime.clockMs())
            return CoreValueResult.Success(_terminals.value)
        } finally {
            scanInFlight.set(false)
        }
    }

    private suspend fun pollThreadsForTerminals(candidates: List<ThreadSummary>, markColdStartScanned: Boolean = false) {
        for (thread in candidates) {
            val parsed = HostScopedThreadId.parse(thread.id, thread.environmentId)
            val envId = parsed.environmentId.ifBlank { thread.environmentId }; val rawTid = parsed.threadId
            if (envId.isBlank() || rawTid.isBlank()) continue
            val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(envId)
            if (transportEnv.isNullOrBlank()) continue
            val params = JSONObject().put("threadId", rawTid).apply { machineRef?.let { put("machine", it) } }
            val askedAt = closures.now()
            val res = runtime.performCanonicalRpc(transportEnv, LiveGoatCoreClientDevSurfaces.METHOD_TERMINAL_LIST, params, "crq-${UUID.randomUUID()}")
            if (res is CoreValueResult.Success) recordListedJsonForThread(envId, rawTid, res.value, askedAt)
            if (markColdStartScanned) coldStartScannedEnvs.add(envId)
        }
    }

    private fun recordListedJsonForThread(envId: String, rawThreadId: String, rawJson: String, askedAt: Long) {
        val root = runCatching { JSONObject(rawJson) }.getOrNull()
        val arr = root?.optJSONArray("terminals") ?: root?.optJSONArray("sessions")
        if (arr == null) { recordListedForThread(envId, rawThreadId, LiveGoatCoreClientDevParsers.parseTerminalSnapshot(rawJson).sessions, askedAt); return }
        val parsed = buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val item = arr.optJSONObject(i)?.let { parseSummaryObject(envId, it) } ?: continue
                add(if (item.threadId.isBlank()) item.copy(threadId = rawThreadId) else item)
            }
        }
        replaceThreadSummariesLocked(envId, rawThreadId, parsed, preserveExistingMeta = false, askedAt = askedAt)
    }

    private fun replaceThreadSummariesLocked(envId: String, rawThreadId: String, listed: List<ThreadsTerminalSummary>, preserveExistingMeta: Boolean, askedAt: Long) {
        val incoming = listed.filterNot { closures.outdates(TerminalKey(it.environmentId, it.sessionId), askedAt) }
        val incomingIds = incoming.mapTo(HashSet()) { it.sessionId }
        synchronized(lock) {
            terminalsByKey.entries.removeAll { (_, cur) ->
                cur.environmentId == envId &&
                    (cur.threadId == rawThreadId || HostScopedThreadId.parse(cur.threadId, envId).threadId == rawThreadId) &&
                    cur.sessionId !in incomingIds
            }
            for (s in incoming) {
                val k = key(s.environmentId, s.sessionId); val prev = terminalsByKey[k]; val running = s.status == TerminalStatus.RUNNING
                terminalsByKey[k] = if (prev != null) s.copy(
                    title = if (preserveExistingMeta && s.title == "Shell") prev.title else s.title,
                    cwd = if (preserveExistingMeta && s.cwd == "~") prev.cwd else s.cwd,
                    needsYou = if (preserveExistingMeta) (running && prev.needsYou) else (s.needsYou || (running && prev.needsYou)),
                    programState = if (running) (s.programState ?: prev.programState) else null,
                    hasRunningSubprocess = running && (if (preserveExistingMeta) prev.hasRunningSubprocess else s.hasRunningSubprocess),
                    programStateTitle = s.programStateTitle ?: prev.programStateTitle,
                    programStateMessage = s.programStateMessage ?: prev.programStateMessage,
                ) else s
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
                if (closures.isClosed(TerminalKey(live.environmentId, live.sessionId))) continue
                val k = key(live.environmentId, live.sessionId); val prev = terminalsByKey[k]
                terminalsByKey[k] = if (prev != null) prev.copy(
                    status = live.status, needsYou = prev.needsYou || live.needsYou,
                    programState = live.programState ?: prev.programState,
                    programStateTitle = live.programStateTitle ?: prev.programStateTitle,
                    programStateMessage = live.programStateMessage ?: prev.programStateMessage,
                    hasRunningSubprocess = live.hasRunningSubprocess || prev.hasRunningSubprocess,
                ) else live
            }
            publishLocked()
        }
    }

    private fun parseSummaryObject(environmentId: String, obj: JSONObject, statusFrame: Boolean = false): ThreadsTerminalSummary? {
        val tid = obj.optNonNullString("terminalId") ?: obj.optNonNullString("id") ?: return null
        val status = when (obj.optNonNullString("status")?.lowercase().orEmpty()) {
            "starting", "running" -> TerminalStatus.RUNNING; "exited" -> TerminalStatus.EXITED
            "closed" -> TerminalStatus.CLOSED; "error" -> TerminalStatus.ERROR
            else -> if (obj.has("live") && !obj.isNull("live") && !obj.optBoolean("live", true)) TerminalStatus.EXITED else TerminalStatus.RUNNING
        }
        val pObj = obj.optJSONObject("programState")
        val pState = pObj?.optNonNullString("state")?.lowercase() ?: if (pObj == null && !statusFrame) obj.optNonNullString("programState")?.lowercase() else null
        val blockedKind = pObj?.optNonNullString("blockedKind")?.lowercase()
        val running = status == TerminalStatus.RUNNING
        return ThreadsTerminalSummary(
            sessionId = tid,
            environmentId = if (statusFrame) environmentId else (obj.optNonNullString("environmentId") ?: environmentId),
            threadId = obj.optNonNullString("threadId").orEmpty(),
            title = obj.optNonNullString("title") ?: "Shell",
            cwd = obj.optNonNullString("cwd") ?: "~",
            status = status,
            needsYou = running && ((!statusFrame && obj.optBoolean("needsYou", false)) || pState == "blocked" || blockedKind != null),
            programState = pState,
            hasRunningSubprocess = running && (pState == "working" || (!statusFrame && obj.optBoolean("hasRunningSubprocess", true))),
            programStateTitle = pObj?.optNonNullString("title") ?: if (statusFrame) null else obj.optNonNullString("programStateTitle"),
            programStateMessage = pObj?.optNonNullString("message") ?: if (statusFrame) null else obj.optNonNullString("programStateMessage"),
        )
    }

    /** Android's [JSONObject.optString] turns [JSONObject.NULL] into literal `"null"`; avoid that trap. */
    private fun JSONObject.optNonNullString(key: String): String? =
        if (!has(key) || isNull(key)) null else (opt(key) as? String)?.trim()?.takeIf { it.isNotEmpty() }

    private companion object {
        const val MAX_THREADS_TO_POLL: Int = 12
        const val SCAN_COOLDOWN_MS: Long = 15_000L
    }
}
