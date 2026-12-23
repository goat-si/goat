package si.goat.mobile.features.devtools

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.yield
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.terminal.TerminalAccess
import si.goat.mobile.features.devtools.terminal.TerminalBuffer
import si.goat.mobile.features.devtools.terminal.TerminalClosures
import si.goat.mobile.features.devtools.terminal.TerminalKey
import si.goat.mobile.features.devtools.terminal.TerminalRawOutput
import si.goat.mobile.features.devtools.terminal.TerminalSubscriptionRoutes
import si.goat.mobile.features.devtools.terminal.mapTerminalWireStatus
import si.goat.mobile.features.devtools.terminal.parseTerminalProgramMeta
import si.goat.mobile.features.devtools.terminal.terminalExitCodeOrNull
import si.goat.mobile.features.devtools.terminal.terminalText
import si.goat.mobile.features.threads.ThreadsTerminalSummary

/**
 * Decodes and aggregates live `HostFrame` terminal streams (`terminal_output`, `terminal_status`,
 * `terminal_exited`, `terminal_resized`) with incremental VT100/PTY `\r` carriage-return handling,
 * ANSI escape preservation, O(1) ring-buffer scrollback eviction, and coalesced scrollback list
 * rebuilds so rapid PTY output bursts never copy the full scrollback list on every chunk.
 *
 * Everything is kept by [TerminalKey], because each computer has its own t1. A session id is either a [TerminalKey.address]
 * or a host's bare id, which is only understood while a single computer has a terminal of that number.
 */
internal class LiveTerminalFrameState(
    private val clockMs: () -> Long,
    private val coalesceScope: CoroutineScope? = null,
    private val outputCoalesceMs: Long = DEFAULT_OUTPUT_COALESCE_MS,
    private val coalesceYieldOnly: Boolean = false,
) {
    internal val subscriptionErrors = HostSubscriptionErrors()
    private val lock = Any()
    private val publishLock = Any()
    private val buffers = LinkedHashMap<TerminalKey, TerminalBuffer>()
    private val sessionFlows = ConcurrentHashMap<TerminalKey, MutableStateFlow<TerminalSessionItem?>>()
    private val revisionCounter = AtomicLong(1L)
    private val sessionPublishGen = ConcurrentHashMap<TerminalKey, Long>()

    /** Unlike a buffer, never replaced: an open terminal screen keeps reading the one it started with. */
    private val rawOutputs = ConcurrentHashMap<TerminalKey, TerminalRawOutput>()

    val routes = TerminalSubscriptionRoutes()

    /** The terminals closed here. Late frames and lists do not bring them back. */
    val closures = TerminalClosures()

    /** Told how far the output on screen reaches, so that a lost connection resumes from there. */
    @Volatile
    var onPosition: (TerminalKey, TerminalCursor) -> Unit = { _, _ -> }

    /** The latest terminal_resume of a terminal: the host sends one before each replay (host-ports terminal/ws/output.rs). */
    @Volatile
    var resumeFor: (environmentId: String, terminalId: String) -> JSONObject? = { _, _ -> null }

    /** Names this phone's current connection to a machine. Every new connection has another name. */
    @Volatile
    var connectionTo: (environmentId: String) -> String = { "" }
    private val _accessByHost = MutableStateFlow<Map<String, TerminalAccess>>(emptyMap())
    /** What each paired host lets this phone do with terminals, by the id the host names itself with. */
    val accessByHost: StateFlow<Map<String, TerminalAccess>> = _accessByHost.asStateFlow()

    fun acceptHello(hello: JSONObject) {
        val hostId = hello.terminalText("environmentId") ?: return
        _accessByHost.update { it + (hostId to TerminalAccess.fromHello(hello)) }
    }

    /** The terminal's output for an emulator: every byte, where [TerminalSessionItem.outputLines] is a log of lines. */
    fun rawOutput(sessionId: String): TerminalRawOutput = synchronized(lock) { rawOutput(locateLocked(sessionId)) }

    private fun rawOutput(key: TerminalKey): TerminalRawOutput = rawOutputs.computeIfAbsent(key) { TerminalRawOutput() }

    /** Whether a bare id could mean a terminal of more than one computer. Nothing may be sent for it then. */
    fun isAmbiguous(sessionId: String): Boolean = synchronized(lock) {
        TerminalKey.parse(sessionId) == null && buffers.keys.count { it.environmentId.isNotBlank() && it.terminalId == sessionId } > 1
    }

    /** Where a new subscription can continue: the end of the output this phone still holds, or null to get all of it. */
    fun resumePosition(sessionId: String): TerminalCursor? = synchronized(lock) { buffers[locateLocked(sessionId)]?.shownUntil }

    private fun ownerOfOpenTerminal(environmentId: String, terminalId: String, root: JSONObject): TerminalKey? =
        routes.ownerOf(environmentId, terminalId, root)?.takeUnless(closures::isClosed)

    private fun locateLocked(sessionId: String): TerminalKey {
        TerminalKey.parse(sessionId)?.let { key ->
            if (key !in buffers && unscoped(key) in buffers) adoptUnscopedLocked(key)
            return key
        }
        return buffers.keys.filter { it.terminalId == sessionId }.singleOrNull() ?: TerminalKey("", sessionId)
    }

    private fun unscoped(key: TerminalKey) = key.copy(environmentId = "")
    private val TerminalSessionItem.key: TerminalKey get() = TerminalKey(environmentId, sessionId)

    /** What was opened or watched before its computer was known belongs to the first computer that reports that id. */
    private fun adoptUnscopedLocked(key: TerminalKey) {
        val from = unscoped(key)
        if (from == key || buffers.containsKey(key)) return
        synchronized(publishLock) {
            buffers.remove(from)?.let { buf ->
                buf.session = buf.session.copy(environmentId = key.environmentId)
                buffers[key] = buf
            }
            if (!rawOutputs.containsKey(key)) rawOutputs.remove(from)?.let { rawOutputs[key] = it }
            if (!sessionFlows.containsKey(key)) sessionFlows.remove(from)?.let { sessionFlows[key] = it }
            sessionPublishGen.remove(from)?.let { sessionPublishGen[key] = maxOf(it, sessionPublishGen[key] ?: 0L) }
        }
    }

    private fun noteReplayLocked(transport: String, key: TerminalKey, buf: TerminalBuffer, subId: String?) {
        val resume = resumeFor(transport, key.terminalId) ?: return
        val resumed = resume.terminalText("subId")
        if (subId != null && resumed != null && resumed != subId) {
            // A terminal of the same number, on another computer behind this relay, resumed since. A new subscription of
            // this one means that it is being replayed too. Other viewers' subscriptions say nothing about that.
            if (buf.attachedSubId == subId || !routes.follows(key, transport, subId)) return
            buf.attachedSubId = subId
            buf.resume = JSONObject().put("subId", subId)
            buf.replaying = true
            return
        }
        if (resume === buf.resume) return
        buf.resume = resume
        buf.attachedSubId = resumed
        buf.replaying = true
    }

    /** The grid ends the replay of the subscription it belongs to, however many frames that took. */
    private fun endReplayLocked(transport: String, key: TerminalKey, buf: TerminalBuffer, subId: String?) {
        val resume = buf.resume?.takeIf { buf.replaying && it.terminalText("subId") == subId } ?: return
        buf.replaying = false
        val epoch = resume.optJSONObject("cursor")?.optLong("epoch") ?: buf.session.cursor.epoch
        val sameShell = !buf.hostLostShellOn.isNullOrEmpty() && buf.hostLostShellOn == connectionTo(transport)
        rawOutput(key).attached(epoch, sameShell)
        buf.hostLostShellOn = null
    }

    /** Diagnostic counter incremented each time a session's scrollback list is rebuilt/copied. */
    internal val scrollbackRebuildCount = AtomicLong(0L)

    fun observeSession(sessionId: String): StateFlow<TerminalSessionItem?> {
        val (flow, flushed) = synchronized(lock) {
            val key = locateLocked(sessionId)
            val shown = buffers[key]?.let { buf ->
                val didFlush = flushBufferOutputLocked(buf, clockMs())
                val gen = if (didFlush) revisionCounter.incrementAndGet() else null
                buf.session to gen
            }
            sessionFlows.computeIfAbsent(key) { MutableStateFlow(shown?.first) } to shown
        }
        if (flushed != null) {
            val (item, gen) = flushed
            if (gen != null) {
                publish(item, gen)
            } else if (flow.value == null) {
                synchronized(publishLock) {
                    if (flow.value == null) flow.value = item
                }
            }
        }
        return flow.asStateFlow()
    }

    fun getSession(sessionId: String): TerminalSessionItem? {
        var published: Pair<TerminalSessionItem, Long>? = null
        val session = synchronized(lock) {
            val key = locateLocked(sessionId)
            val buf = buffers[key] ?: return null
            if (flushBufferOutputLocked(buf, clockMs())) {
                published = buf.session to revisionCounter.incrementAndGet()
            }
            buf.session
        }
        published?.let { (item, gen) -> publish(item, gen) }
        return session
    }

    fun snapshotForThread(
        environmentId: String?,
        threadId: String?,
        preferredActiveId: String? = null,
    ): TerminalSnapshot {
        val flushedItems = ArrayList<Pair<TerminalSessionItem, Long>>()
        val snapshot = synchronized(lock) {
            val nowMs = clockMs()
            val rawTid = threadId?.let { HostScopedThreadId.parse(it).threadId }.orEmpty()
            val matching = ArrayList<TerminalSessionItem>()
            for (buf in buffers.values) {
                val s = buf.session
                val envOk = environmentId.isNullOrBlank() || s.environmentId.isBlank() || s.environmentId == environmentId
                val threadOk = rawTid.isEmpty() || s.threadId.isBlank() || HostScopedThreadId.parse(s.threadId).threadId == rawTid
                if (envOk && threadOk) {
                    if (flushBufferOutputLocked(buf, nowMs)) {
                        flushedItems.add(buf.session to revisionCounter.incrementAndGet())
                    }
                    matching.add(buf.session)
                }
            }
            val preferred = preferredActiveId?.let(TerminalKey::rawId)
            val active = preferred?.takeIf { id -> matching.any { it.sessionId == id } } ?: matching.firstOrNull()?.sessionId ?: preferred
            TerminalSnapshot(
                revision = revisionCounter.incrementAndGet(),
                activeSessionId = active,
                sessions = matching,
            )
        }
        for ((item, gen) in flushedItems) publish(item, gen)
        return snapshot
    }

    fun seedSessions(environmentId: String, sessions: List<TerminalSessionItem>) {
        val updated = ArrayList<Pair<TerminalSessionItem, Long>>(sessions.size)
        synchronized(lock) {
            for (raw in sessions) {
                val seeded = if (raw.environmentId.isBlank() && environmentId.isNotBlank()) {
                    raw.copy(environmentId = environmentId)
                } else {
                    raw
                }
                adoptUnscopedLocked(seeded.key)
                val existing = buffers[seeded.key]
                if (existing == null) {
                    val buf = TerminalBuffer(seeded)
                    buf.committedLines.addAll(seeded.outputLines)
                    buf.lineCounter = seeded.outputLines.size.toLong()
                    buffers[seeded.key] = buf
                    updated.add(seeded to revisionCounter.incrementAndGet())
                } else {
                    flushBufferOutputLocked(existing, clockMs())
                    val nextCwd = seeded.cwd.ifBlank { existing.session.cwd }
                    val merged = existing.session.copy(
                        environmentId = seeded.environmentId.ifBlank { existing.session.environmentId },
                        threadId = seeded.threadId.ifBlank { existing.session.threadId },
                        cwd = nextCwd,
                        worktreePath = seeded.worktreePath
                            ?: if (nextCwd == existing.session.cwd) existing.session.worktreePath else null,
                        status = seeded.status,
                        exitCode = seeded.exitCode ?: existing.session.exitCode,
                        dimensions = seeded.dimensions,
                        metadata = existing.session.metadata.copy(
                            title = seeded.metadata.title.ifBlank { existing.session.metadata.title },
                            scrollbackLines = maxOf(seeded.metadata.scrollbackLines, existing.session.outputLines.size),
                        ),
                    )
                    existing.session = merged
                    updated.add(merged to revisionCounter.incrementAndGet())
                }
            }
        }
        for ((item, gen) in updated) publish(item, gen)
    }

    /** A terminal this phone just opened. */
    fun seedSession(environmentId: String, session: TerminalSessionItem): TerminalSessionItem {
        closures.reopened(TerminalKey(session.environmentId.ifBlank { environmentId }, session.sessionId))
        seedSessions(environmentId, listOf(session))
        return getSession(TerminalKey(session.environmentId.ifBlank { environmentId }, session.sessionId).address) ?: session
    }

    fun clearScrollback(sessionId: String): TerminalSessionItem? {
        val (updated, gen) = synchronized(lock) {
            val key = locateLocked(sessionId)
            val buf = buffers[key] ?: return null
            buf.pendingFlushJob?.cancel()
            buf.pendingFlushJob = null
            buf.resetOutput()
            rawOutput(key).clear()
            buf.session = buf.session.copy(
                outputLines = emptyList(),
                metadata = buf.session.metadata.copy(scrollbackLines = 0),
            )
            buf.session to revisionCounter.incrementAndGet()
        }
        publish(updated, gen)
        return updated
    }

    fun updateDimensions(sessionId: String, cols: Int, rows: Int): TerminalSessionItem? {
        val clamped = TerminalDimensions(cols = cols.coerceIn(20, 500), rows = rows.coerceIn(5, 200))
        val (updated, gen) = synchronized(lock) {
            val key = locateLocked(sessionId)
            val buf = buffers[key] ?: return null
            flushBufferOutputLocked(buf, clockMs())
            buf.session = buf.session.copy(dimensions = clamped)
            buf.session to revisionCounter.incrementAndGet()
        }
        publish(updated, gen)
        return updated
    }

    fun removeSession(sessionId: String) = forget { listOf(locateLocked(sessionId)) }

    /** Drops this thread's ended terminals that the host no longer lists (a restarted terminal's old id). */
    fun forgetEndedSessions(environmentId: String, rawThreadId: String, stillListed: Set<String>) = forget {
        buffers.filterValues { buf ->
            val item = buf.session
            item.environmentId == environmentId && item.threadId == rawThreadId && item.sessionId !in stillListed &&
                (item.status == TerminalStatus.EXITED || item.status == TerminalStatus.CLOSED)
        }.keys.toList()
    }

    fun clearEnvironment(environmentId: String) {
        closures.clearEnvironment(environmentId)
        forget { buffers.keys.filter { it.environmentId == environmentId } }
    }

    private fun forget(selectLocked: () -> List<TerminalKey>) {
        val (keys, gen) = synchronized(lock) {
            val selected = selectLocked()
            selected.forEach { key -> buffers.remove(key)?.pendingFlushJob?.cancel(); rawOutputs[key]?.clear() }
            selected to revisionCounter.incrementAndGet()
        }
        synchronized(publishLock) {
            for (key in keys) {
                if (gen < (sessionPublishGen[key] ?: 0L)) continue
                sessionPublishGen[key] = gen
                sessionFlows[key]?.value = null
            }
        }
    }

    /** Marks a session as reattaching. Its id, output and grid stay: the shell behind it is untouched. */
    fun markReconnecting(sessionId: String): TerminalSessionItem? {
        val (updated, gen) = synchronized(lock) {
            val key = locateLocked(sessionId)
            val buf = buffers[key] ?: return null
            flushBufferOutputLocked(buf, clockMs())
            rawOutput(key).detached()
            buf.session = buf.session.copy(
                status = TerminalStatus.RECONNECTING,
                reconnectGeneration = buf.session.reconnectGeneration + 1L,
            )
            buf.session to revisionCounter.incrementAndGet()
        }
        publish(updated, gen)
        return updated
    }

    fun handleTerminalOutput(environmentId: String, root: JSONObject) {
        val terminalId = root.terminalText("terminalId") ?: return
        val data = root.optString("data", "")
        val reset = root.optBoolean("reset", false)
        val cursorObj = root.optJSONObject("cursor")
        val nowMs = clockMs()
        var immediatePublish: Pair<TerminalSessionItem, Long>? = null
        synchronized(lock) {
            val key = ownerOfOpenTerminal(environmentId, terminalId, root) ?: return
            val buf = getOrCreateBufferLocked(key, root)
            noteReplayLocked(environmentId, key, buf, root.terminalText("subId"))
            val prevCursor = buf.session.cursor
            val frameCursor = if (cursorObj != null) {
                val position = when {
                    cursorObj.has("position") && !cursorObj.isNull("position") ->
                        cursorObj.optLong("position", prevCursor.byteOffset + data.length)
                    else ->
                        cursorObj.optLong("byteOffset", prevCursor.byteOffset + data.length)
                }
                TerminalCursor(
                    epoch = cursorObj.optLong("epoch", prevCursor.epoch),
                    byteOffset = position,
                )
            } else {
                prevCursor.copy(byteOffset = prevCursor.byteOffset + data.length)
            }
            // Another epoch is another buffer: a new shell, or one that was cleared.
            val startsOver = reset || (cursorObj != null && buf.shownUntil?.let { it.epoch != frameCursor.epoch } == true)
            if (startsOver) {
                buf.resetOutput()
                buf.shownUntil = null
            }
            val unseen = if (cursorObj != null) buf.unseenPart(data, frameCursor) else data
            // A replay starts further back; what is shown already does not go back with it.
            val nextCursor = buf.shownUntil?.takeIf { cursorObj != null && it.byteOffset > frameCursor.byteOffset } ?: frameCursor
            if (cursorObj != null) buf.shownUntil = nextCursor
            // After a gap the screen's state is unknown, so an emulator starts over with what the host still has.
            val skippedOutput = root.optBoolean("gap", false) && unseen.isNotEmpty()
            rawOutput(key).run {
                write(unseen, startsOver = startsOver || skippedOutput, isReplay = buf.replaying)
                if (!buf.replaying && cursorObj != null) followEpoch(frameCursor.epoch)
            }
            val bells = if (unseen.isNotEmpty()) buf.appendChunk(unseen) else 0L
            // New output proves the shell is alive again after a drop. An ended shell stays ended: a subscription to it
            // replays its old output first.
            val resumed = when (buf.session.status) {
                TerminalStatus.STARTING, TerminalStatus.RECONNECTING, TerminalStatus.ERROR -> true
                else -> false
            }
            if (resumed) buf.awaitingNewShell = false
            val approxLines = buf.committedLines.size + if (buf.activeLine.isNotEmpty()) 1 else 0
            buf.session = buf.session.copy(
                status = if (resumed) TerminalStatus.RUNNING else buf.session.status,
                exitCode = if (resumed) null else buf.session.exitCode,
                cursor = nextCursor,
                metadata = buf.session.metadata.copy(
                    scrollbackLines = approxLines,
                    bellCount = buf.session.metadata.bellCount + bells,
                    lastOutputAtMs = nowMs,
                ),
            )
            buf.outputDirty = true

            val hasObserver = (sessionFlows[key]?.subscriptionCount?.value ?: 0) > 0
            if (hasObserver) {
                if (coalesceScope != null && (outputCoalesceMs > 0L || coalesceYieldOnly)) {
                    if (buf.pendingFlushJob?.isActive != true) {
                        buf.pendingFlushJob = coalesceScope.launch {
                            if (coalesceYieldOnly) {
                                yield()
                            } else {
                                delay(outputCoalesceMs)
                            }
                            flushSessionOutput(key)
                        }
                    }
                } else if (outputCoalesceMs <= 0L || buf.lastFlushMs == Long.MIN_VALUE || nowMs - buf.lastFlushMs >= outputCoalesceMs) {
                    flushBufferOutputLocked(buf, nowMs)
                    immediatePublish = buf.session to revisionCounter.incrementAndGet()
                }
            }
        }
        immediatePublish?.let { (item, gen) -> publishOutput(item, gen) }
    }

    private fun publishOutput(item: TerminalSessionItem, gen: Long) {
        publish(item, gen)
        onPosition(item.key, item.cursor)
    }

    private fun flushSessionOutput(key: TerminalKey) {
        val (updated, gen) = synchronized(lock) {
            val buf = buffers[key] ?: return
            buf.pendingFlushJob = null
            if (!flushBufferOutputLocked(buf, clockMs())) return
            buf.session to revisionCounter.incrementAndGet()
        }
        publishOutput(updated, gen)
    }

    private fun flushBufferOutputLocked(buf: TerminalBuffer, nowMs: Long): Boolean {
        if (!buf.outputDirty) return false
        buf.outputDirty = false
        buf.lastFlushMs = nowMs
        scrollbackRebuildCount.incrementAndGet()
        val nextLines = buf.rebuildOutputLines()
        buf.session = buf.session.copy(
            outputLines = nextLines,
            metadata = buf.session.metadata.copy(scrollbackLines = nextLines.size),
        )
        return true
    }

    fun handleTerminalStatus(environmentId: String, root: JSONObject) {
        val terminalId = root.terminalText("terminalId") ?: return
        val wireStatus = root.terminalText("status")?.lowercase().orEmpty()
        val live = root.optBoolean("live", true)
        val exitCode = root.terminalExitCodeOrNull()
        val programMeta = parseTerminalProgramMeta(root)
        val (updated, gen) = synchronized(lock) {
            val key = ownerOfOpenTerminal(environmentId, terminalId, root) ?: return
            val buf = getOrCreateBufferLocked(key, root)
            flushBufferOutputLocked(buf, clockMs())
            val mappedStatus = mapTerminalWireStatus(wireStatus, live)
            buf.programMeta = programMeta
            if (mappedStatus.isInteractive) buf.awaitingNewShell = false
            buf.session = buf.session.copy(
                status = mappedStatus,
                exitCode = if (mappedStatus.isInteractive) null else exitCode ?: buf.session.exitCode,
            )
            buf.session to revisionCounter.incrementAndGet()
        }
        publish(updated, gen)
    }

    fun handleTerminalExited(environmentId: String, root: JSONObject) {
        val terminalId = root.terminalText("terminalId") ?: return
        val exitCode = root.terminalExitCodeOrNull()
        val reason = root.terminalText("reason").orEmpty()
        val (updated, gen) = synchronized(lock) {
            val key = ownerOfOpenTerminal(environmentId, terminalId, root) ?: return
            val buf = getOrCreateBufferLocked(key, root)
            flushBufferOutputLocked(buf, clockMs())
            val nextStatus = when (reason.lowercase()) {
                "closed", "user_closed" -> TerminalStatus.CLOSED
                "core_disconnected", "disconnected", "not_owned", "host_shutdown", "server_stop", "holder_lost" -> TerminalStatus.ERROR
                // The host starts a new shell and this subscription continues with it (terminal.rs
                // TerminalExitReason::Signaled). If it gives up, a second exit frame carries the final reason.
                "signaled" -> if (buf.awaitingNewShell) TerminalStatus.EXITED else TerminalStatus.RECONNECTING
                else -> TerminalStatus.EXITED
            }
            buf.awaitingNewShell = nextStatus == TerminalStatus.RECONNECTING
            buf.hostLostShellOn = if (reason.equals("core_disconnected", ignoreCase = true)) connectionTo(environmentId) else null
            if (nextStatus == TerminalStatus.RECONNECTING || nextStatus == TerminalStatus.ERROR) rawOutput(key).detached()
            buf.programMeta = buf.programMeta.copy(hasRunningSubprocess = false, needsYou = false)
            buf.session = buf.session.copy(
                status = nextStatus,
                // Someone closed this terminal: the signal that did it is not a failure of the shell.
                exitCode = if (reason.equals("killed", ignoreCase = true)) null else exitCode ?: buf.session.exitCode,
            )
            buf.session to revisionCounter.incrementAndGet()
        }
        publish(updated, gen)
    }

    fun handleTerminalResized(environmentId: String, root: JSONObject) {
        val terminalId = root.terminalText("terminalId") ?: return
        val cols = root.optInt("cols", 0)
        val rows = root.optInt("rows", 0)
        if (cols <= 0 || rows <= 0) return
        val (updated, gen) = synchronized(lock) {
            val key = ownerOfOpenTerminal(environmentId, terminalId, root) ?: return
            val buf = getOrCreateBufferLocked(key, root)
            noteReplayLocked(environmentId, key, buf, root.terminalText("subId"))
            endReplayLocked(environmentId, key, buf, root.terminalText("subId"))
            flushBufferOutputLocked(buf, clockMs())
            buf.session = buf.session.copy(
                dimensions = TerminalDimensions(
                    cols = cols.coerceIn(20, 500),
                    rows = rows.coerceIn(5, 200),
                ),
            )
            buf.session to revisionCounter.incrementAndGet()
        }
        publish(updated, gen)
    }

    fun liveThreadsTerminalSummaries(): List<ThreadsTerminalSummary> = synchronized(lock) {
        buffers.values.map { buf ->
            val s = buf.session
            val meta = buf.programMeta
            ThreadsTerminalSummary(
                sessionId = s.sessionId,
                environmentId = s.environmentId,
                threadId = s.threadId,
                title = s.metadata.title,
                cwd = s.cwd,
                status = s.status,
                needsYou = meta.needsYou || s.metadata.bellCount > 0L,
                programState = meta.programState,
                hasRunningSubprocess = meta.hasRunningSubprocess || s.status == TerminalStatus.RUNNING,
                programStateTitle = meta.programStateTitle,
                programStateMessage = meta.programStateMessage,
            )
        }
    }

    private fun getOrCreateBufferLocked(
        key: TerminalKey,
        root: JSONObject,
    ): TerminalBuffer {
        adoptUnscopedLocked(key)
        buffers[key]?.let { return it }
        val threadId = root.terminalText("threadId").orEmpty()
        val cwd = root.terminalText("cwd") ?: "~"
        val title = root.terminalText("title") ?: "Shell"
        val worktreePath = root.terminalText("worktreePath")
        val initial = TerminalSessionItem(
            sessionId = key.terminalId,
            environmentId = key.environmentId,
            threadId = threadId,
            cwd = cwd,
            status = TerminalStatus.RUNNING,
            metadata = TerminalMetadata(title = title, scrollbackLines = 0),
            worktreePath = worktreePath,
        )
        return TerminalBuffer(initial).also { buffers[key] = it }
    }

    private fun publish(session: TerminalSessionItem, gen: Long = revisionCounter.incrementAndGet()) {
        synchronized(publishLock) {
            val prev = sessionPublishGen[session.key] ?: 0L
            if (gen < prev) return
            sessionPublishGen[session.key] = gen
            sessionFlows.computeIfAbsent(session.key) { MutableStateFlow(session) }.value = session
        }
    }

    companion object {
        const val DEFAULT_OUTPUT_COALESCE_MS: Long = 16L
    }
}
