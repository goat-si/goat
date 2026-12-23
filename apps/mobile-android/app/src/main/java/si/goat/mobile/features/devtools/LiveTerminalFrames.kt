package si.goat.mobile.features.devtools

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.yield
import org.json.JSONObject
import java.util.ArrayDeque
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.terminal.TerminalAccess
import si.goat.mobile.features.devtools.terminal.TerminalRawOutput
import si.goat.mobile.features.threads.ThreadsTerminalSummary

/**
 * Optional live terminal stream & resize seam implemented by [LiveGoatCoreClient] and forwarded by
 * [CutoverGatedGoatCoreClient]. Keeps [GoatCoreClient] fakes untouched while giving
 * [si.goat.mobile.features.devtools.terminal.TerminalViewModel] live WS frames and PTY resize RPCs.
 */
interface LiveTerminalStreamClient {
    fun observeTerminalSession(sessionId: String): StateFlow<TerminalSessionItem?>

    suspend fun resizeTerminalSession(
        sessionId: String,
        cols: Int,
        rows: Int,
        threadId: String? = null,
    ): CoreValueResult<TerminalDimensions>
}

/**
 * Decodes and aggregates live `HostFrame` terminal streams (`terminal_output`, `terminal_status`,
 * `terminal_exited`, `terminal_resized`) with incremental VT100/PTY `\r` carriage-return handling,
 * ANSI escape preservation, O(1) ring-buffer scrollback eviction, and coalesced scrollback list
 * rebuilds so rapid PTY output bursts never copy the full scrollback list on every chunk.
 */
internal class LiveTerminalFrameState(
    private val clockMs: () -> Long,
    private val coalesceScope: CoroutineScope? = null,
    private val outputCoalesceMs: Long = DEFAULT_OUTPUT_COALESCE_MS,
    private val coalesceYieldOnly: Boolean = false,
) {
    private data class ProgramMeta(
        val needsYou: Boolean = false,
        val programState: String? = null,
        val hasRunningSubprocess: Boolean = false,
        val programStateTitle: String? = null,
        val programStateMessage: String? = null,
    )

    private class TerminalBuffer(
        var session: TerminalSessionItem,
        var programMeta: ProgramMeta = ProgramMeta(),
    ) {
        val committedLines = ArrayDeque<TerminalOutputLine>()
        val activeLine = StringBuilder()
        var pendingCarriageReturn: Boolean = false
        var lineCounter: Long = 0L
        var outputDirty: Boolean = false
        var lastFlushMs: Long = Long.MIN_VALUE
        var pendingFlushJob: Job? = null

        /** End of the output shown so far, once the host has reported one. */
        var shownUntil: TerminalCursor? = null

        /** The host said that a new shell follows. A second such exit means that it gave up. */
        var awaitingNewShell: Boolean = false

        /** The terminal_resume this output follows. What comes after it is a replay until the host names the grid. */
        var resume: JSONObject? = null
        var replaying: Boolean = false

        // This phone's connection when the host lost its own to the shell, which runs on and gets a new epoch. If this
        // phone was away as well, the shell may have been replaced unseen.
        var hostLostShellOn: String? = null

        /**
         * The part of a frame that is not on screen yet. A new subscription without a cursor replays the terminal's whole
         * buffer, and the host marks that with reset only when the client named an older epoch
         * (crates/goat2-host-terminal/src/terminal/service.rs read_locked). A second subscription repeats every frame.
         * Each frame names the byte where it ends, so whatever lies before the end of the shown output is skipped.
         *
         * A byte that is not UTF-8 arrives as U+FFFD but counts as one byte on the host, so it is counted as one here.
         */
        fun unseenPart(data: String, next: TerminalCursor): String {
            val shown = shownUntil?.takeIf { it.epoch == next.epoch } ?: return data
            var room = next.byteOffset - shown.byteOffset
            var start = data.length
            while (start > 0) {
                val codePoint = data.codePointBefore(start)
                room -= when {
                    codePoint < 0x80 || codePoint == 0xFFFD -> 1
                    codePoint < 0x800 -> 2
                    codePoint < 0x10000 -> 3
                    else -> 4
                }
                if (room < 0) break
                start -= Character.charCount(codePoint)
            }
            return data.substring(start)
        }

        fun resetOutput() {
            committedLines.clear()
            activeLine.setLength(0)
            pendingCarriageReturn = false
            outputDirty = false
        }

        fun trimCommittedToCap() {
            val cap = maxOf(1, session.metadata.scrollbackLimit)
            val maxCommitted = if (activeLine.isNotEmpty()) (cap - 1).coerceAtLeast(0) else cap
            while (committedLines.size > maxCommitted) {
                committedLines.removeFirst()
            }
        }

        fun rebuildOutputLines(): List<TerminalOutputLine> {
            trimCommittedToCap()
            val hasActive = activeLine.isNotEmpty()
            val out = ArrayList<TerminalOutputLine>(committedLines.size + if (hasActive) 1 else 0)
            out.addAll(committedLines)
            if (hasActive) {
                out.add(TerminalOutputLine(id = "${session.sessionId}:active:${lineCounter}", text = activeLine.toString()))
            }
            return out
        }

        /**
         * Processes a raw PTY UTF-8 chunk incrementally:
         * - `\r\n` or `\n` commits the current line to scrollback.
         * - Bare `\r` (including across chunk boundaries) marks an in-place line overwrite so
         *   progress bars / spinners overwrite the active line cleanly instead of duplicating lines.
         * - CSI `2J` / `3J` clears screen/scrollback; CSI `2K` clears the active line.
         * - Bare BEL (`\u0007`, outside OSC) increments bellCount.
         * - SGR ANSI color sequences are preserved for `TerminalAnsiParser` to style.
         */
        fun appendChunk(data: String): Long {
            var bells = 0L
            var i = 0
            while (i < data.length) {
                val ch = data[i]
                if (pendingCarriageReturn) {
                    pendingCarriageReturn = false
                    if (ch == '\n') {
                        commitActiveLine()
                        i += 1
                        continue
                    } else {
                        // Bare CR followed by non-LF: keep line for VT100 `\r` overwrite semantics
                        // by appending `\r` into activeLine unless we overwrite from col 0.
                        // Replacing activeLine when it contains no partial escape yields clean progress lines,
                        // while retaining `\r` lets TerminalAnsiParser resolve partial overwrites precisely.
                        activeLine.append('\r')
                    }
                }
                when (ch) {
                    '\r' -> {
                        pendingCarriageReturn = true
                        i += 1
                    }
                    '\n' -> {
                        commitActiveLine()
                        i += 1
                    }
                    '\u0007' -> {
                        bells += 1L
                        i += 1
                    }
                    '\u001B' -> {
                        val consumed = handleEscapeSequence(data, i)
                        i += consumed
                    }
                    else -> {
                        activeLine.append(ch)
                        i += 1
                    }
                }
            }
            trimCommittedToCap()
            return bells
        }

        private fun handleEscapeSequence(data: String, start: Int): Int {
            if (start + 1 >= data.length) {
                activeLine.append(data[start])
                return 1
            }
            val next = data[start + 1]
            if (next == '[') { // CSI
                var j = start + 2
                while (j < data.length && data[j].code in 0x30..0x3F) j++
                while (j < data.length && data[j].code in 0x20..0x2F) j++
                if (j < data.length && data[j].code in 0x40..0x7E) {
                    val params = data.substring(start + 2, j)
                    val finalChar = data[j]
                    val len = j - start + 1
                    when (finalChar) {
                        'J' -> {
                            val mode = params.toIntOrNull() ?: 0
                            if (mode == 2 || mode == 3) {
                                resetOutput()
                                return len
                            }
                        }
                        'H', 'f' -> {
                            if (params.isEmpty() || params == "1;1") {
                                activeLine.setLength(0)
                                return len
                            }
                        }
                    }
                    activeLine.append(data, start, j + 1)
                    return len
                }
            } else if (next == ']') { // OSC ... BEL or ST (ESC \)
                var j = start + 2
                while (j < data.length) {
                    if (data[j] == '\u0007') {
                        maybeUpdateTitleFromOsc(data.substring(start + 2, j))
                        return j - start + 1
                    }
                    if (data[j] == '\u001B' && j + 1 < data.length && data[j + 1] == '\\') {
                        maybeUpdateTitleFromOsc(data.substring(start + 2, j))
                        return j - start + 2
                    }
                    j++
                }
                return data.length - start
            }
            activeLine.append(data[start])
            return 1
        }

        private fun maybeUpdateTitleFromOsc(payload: String) {
            val sep = payload.indexOf(';')
            if (sep <= 0) return
            val code = payload.substring(0, sep)
            if (code == "0" || code == "2") {
                val title = payload.substring(sep + 1).trim().take(128)
                if (title.isNotEmpty()) {
                    session = session.copy(metadata = session.metadata.copy(title = title))
                }
            }
        }

        private fun commitActiveLine() {
            lineCounter += 1L
            committedLines.addLast(
                TerminalOutputLine(
                    id = "${session.sessionId}:$lineCounter",
                    text = activeLine.toString(),
                ),
            )
            activeLine.setLength(0)
        }
    }

    internal val subscriptionErrors = HostSubscriptionErrors()
    private val lock = Any()
    private val publishLock = Any()
    private val buffers = LinkedHashMap<String, TerminalBuffer>()
    private val sessionFlows = ConcurrentHashMap<String, MutableStateFlow<TerminalSessionItem?>>()
    private val revisionCounter = AtomicLong(1L)
    private val sessionPublishGen = ConcurrentHashMap<String, Long>()

    /** Unlike a buffer, never replaced: an open terminal screen keeps reading the one it started with. */
    private val rawOutputs = ConcurrentHashMap<String, TerminalRawOutput>()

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
        val hostId = hello.optNonNullString("environmentId") ?: return
        _accessByHost.update { it + (hostId to TerminalAccess.fromHello(hello)) }
    }

    /** The terminal's output for an emulator: every byte, where [TerminalSessionItem.outputLines] is a log of lines. */
    fun rawOutput(sessionId: String): TerminalRawOutput = rawOutputs.computeIfAbsent(sessionId) { TerminalRawOutput() }

    private fun noteReplayLocked(environmentId: String, terminalId: String, buf: TerminalBuffer) {
        val resume = resumeFor(environmentId, terminalId) ?: return
        if (resume === buf.resume) return
        buf.resume = resume
        buf.replaying = true
    }

    /** The grid ends the replay of the subscription it belongs to, however many frames that took. */
    private fun endReplayLocked(environmentId: String, terminalId: String, buf: TerminalBuffer, subId: String?) {
        val resume = buf.resume?.takeIf { buf.replaying && it.optNonNullString("subId") == subId } ?: return
        buf.replaying = false
        val epoch = resume.optJSONObject("cursor")?.optLong("epoch") ?: buf.session.cursor.epoch
        val sameShell = !buf.hostLostShellOn.isNullOrEmpty() && buf.hostLostShellOn == connectionTo(environmentId)
        rawOutput(terminalId).attached(epoch, sameShell)
        buf.hostLostShellOn = null
    }

    /** Diagnostic counter incremented each time a session's scrollback list is rebuilt/copied. */
    internal val scrollbackRebuildCount = AtomicLong(0L)

    fun observeSession(sessionId: String): StateFlow<TerminalSessionItem?> {
        val flushed = synchronized(lock) {
            buffers[sessionId]?.let { buf ->
                val didFlush = flushBufferOutputLocked(buf, clockMs())
                val gen = if (didFlush) revisionCounter.incrementAndGet() else null
                buf.session to gen
            }
        }
        val flow = sessionFlows.computeIfAbsent(sessionId) { MutableStateFlow(flushed?.first) }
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
            val buf = buffers[sessionId] ?: return null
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
            val active = preferredActiveId?.takeIf { id -> matching.any { it.sessionId == id } }
                ?: matching.firstOrNull()?.sessionId
                ?: preferredActiveId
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
                val existing = buffers[seeded.sessionId]
                if (existing == null) {
                    val buf = TerminalBuffer(seeded)
                    buf.committedLines.addAll(seeded.outputLines)
                    buf.lineCounter = seeded.outputLines.size.toLong()
                    buffers[seeded.sessionId] = buf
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

    fun seedSession(environmentId: String, session: TerminalSessionItem): TerminalSessionItem {
        seedSessions(environmentId, listOf(session))
        return getSession(session.sessionId) ?: session
    }

    fun clearScrollback(sessionId: String): TerminalSessionItem? {
        val (updated, gen) = synchronized(lock) {
            val buf = buffers[sessionId] ?: return null
            buf.pendingFlushJob?.cancel()
            buf.pendingFlushJob = null
            buf.resetOutput()
            rawOutput(sessionId).clear()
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
            val buf = buffers[sessionId] ?: return null
            flushBufferOutputLocked(buf, clockMs())
            buf.session = buf.session.copy(dimensions = clamped)
            buf.session to revisionCounter.incrementAndGet()
        }
        publish(updated, gen)
        return updated
    }

    fun removeSession(sessionId: String) {
        val gen = synchronized(lock) {
            buffers.remove(sessionId)?.pendingFlushJob?.cancel()
            rawOutputs[sessionId]?.clear()
            revisionCounter.incrementAndGet()
        }
        synchronized(publishLock) {
            val prev = sessionPublishGen[sessionId] ?: 0L
            if (gen >= prev) {
                sessionPublishGen[sessionId] = gen
                sessionFlows[sessionId]?.value = null
            }
        }
    }

    /** Marks a session as reattaching. Its id, output and grid stay: the shell behind it is untouched. */
    fun markReconnecting(sessionId: String): TerminalSessionItem? {
        val (updated, gen) = synchronized(lock) {
            val buf = buffers[sessionId] ?: return null
            flushBufferOutputLocked(buf, clockMs())
            rawOutput(sessionId).detached()
            buf.session = buf.session.copy(
                status = TerminalStatus.RECONNECTING,
                reconnectGeneration = buf.session.reconnectGeneration + 1L,
            )
            buf.session to revisionCounter.incrementAndGet()
        }
        publish(updated, gen)
        return updated
    }

    /** Ended sessions of one thread, for dropping those the host no longer lists (a restarted terminal's old id). */
    fun endedSessionIds(environmentId: String, rawThreadId: String): Set<String> = synchronized(lock) {
        buffers.values.map { it.session }.filter {
            it.environmentId == environmentId && it.threadId == rawThreadId &&
                (it.status == TerminalStatus.EXITED || it.status == TerminalStatus.CLOSED)
        }.mapTo(mutableSetOf()) { it.sessionId }
    }

    fun clearEnvironment(environmentId: String) {
        val (removedIds, gen) = synchronized(lock) {
            val ids = buffers.values.filter { it.session.environmentId == environmentId }.map { it.session.sessionId }
            ids.forEach { buffers.remove(it)?.pendingFlushJob?.cancel(); rawOutputs[it]?.clear() }
            ids to revisionCounter.incrementAndGet()
        }
        synchronized(publishLock) {
            removedIds.forEach { id ->
                val prev = sessionPublishGen[id] ?: 0L
                if (gen >= prev) {
                    sessionPublishGen[id] = gen
                    sessionFlows[id]?.value = null
                }
            }
        }
    }

    fun handleTerminalOutput(environmentId: String, root: JSONObject) {
        val terminalId = root.optString("terminalId", "").trim()
        if (terminalId.isEmpty()) return
        val data = root.optString("data", "")
        val reset = root.optBoolean("reset", false)
        val cursorObj = root.optJSONObject("cursor")
        val nowMs = clockMs()
        var immediatePublish: Pair<TerminalSessionItem, Long>? = null
        synchronized(lock) {
            val buf = getOrCreateBufferLocked(environmentId, terminalId, root)
            noteReplayLocked(environmentId, terminalId, buf)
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
            rawOutput(terminalId).run {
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

            val hasObserver = (sessionFlows[terminalId]?.subscriptionCount?.value ?: 0) > 0
            if (hasObserver) {
                if (coalesceScope != null && (outputCoalesceMs > 0L || coalesceYieldOnly)) {
                    if (buf.pendingFlushJob?.isActive != true) {
                        buf.pendingFlushJob = coalesceScope.launch {
                            if (coalesceYieldOnly) {
                                yield()
                            } else {
                                delay(outputCoalesceMs)
                            }
                            flushSessionOutput(terminalId)
                        }
                    }
                } else if (outputCoalesceMs <= 0L || buf.lastFlushMs == Long.MIN_VALUE || nowMs - buf.lastFlushMs >= outputCoalesceMs) {
                    flushBufferOutputLocked(buf, nowMs)
                    immediatePublish = buf.session to revisionCounter.incrementAndGet()
                }
            }
        }
        immediatePublish?.let { (item, gen) -> publish(item, gen) }
    }

    internal fun flushSessionOutput(sessionId: String) {
        val (updated, gen) = synchronized(lock) {
            val buf = buffers[sessionId] ?: return
            buf.pendingFlushJob = null
            if (!flushBufferOutputLocked(buf, clockMs())) return
            buf.session to revisionCounter.incrementAndGet()
        }
        publish(updated, gen)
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
        val terminalId = root.optNonNullString("terminalId") ?: return
        val wireStatus = root.optNonNullString("status")?.lowercase().orEmpty()
        val live = root.optBoolean("live", true)
        val exitCode = root.exitCodeOrNull()
        val programMeta = parseProgramMeta(root)
        val (updated, gen) = synchronized(lock) {
            val buf = getOrCreateBufferLocked(environmentId, terminalId, root)
            flushBufferOutputLocked(buf, clockMs())
            val mappedStatus = mapWireStatus(wireStatus, live)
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
        val terminalId = root.optNonNullString("terminalId") ?: return
        val exitCode = root.exitCodeOrNull()
        val reason = root.optNonNullString("reason").orEmpty()
        val (updated, gen) = synchronized(lock) {
            val buf = getOrCreateBufferLocked(environmentId, terminalId, root)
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
            if (nextStatus == TerminalStatus.RECONNECTING || nextStatus == TerminalStatus.ERROR) rawOutput(terminalId).detached()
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
        val terminalId = root.optNonNullString("terminalId") ?: return
        val cols = root.optInt("cols", 0)
        val rows = root.optInt("rows", 0)
        if (cols <= 0 || rows <= 0) return
        val (updated, gen) = synchronized(lock) {
            val buf = getOrCreateBufferLocked(environmentId, terminalId, root)
            noteReplayLocked(environmentId, terminalId, buf)
            endReplayLocked(environmentId, terminalId, buf, root.optNonNullString("subId"))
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
        environmentId: String,
        terminalId: String,
        root: JSONObject,
    ): TerminalBuffer {
        buffers[terminalId]?.let { return it }
        val threadId = root.optNonNullString("threadId").orEmpty()
        val cwd = root.optNonNullString("cwd") ?: "~"
        val title = root.optNonNullString("title") ?: "Shell"
        val worktreePath = root.optNonNullString("worktreePath")
        val initial = TerminalSessionItem(
            sessionId = terminalId,
            environmentId = environmentId,
            threadId = threadId,
            cwd = cwd,
            status = TerminalStatus.RUNNING,
            metadata = TerminalMetadata(title = title, scrollbackLines = 0),
            worktreePath = worktreePath,
        )
        return TerminalBuffer(initial).also { buffers[terminalId] = it }
    }

    private fun mapWireStatus(raw: String, live: Boolean): TerminalStatus = when (raw) {
        "starting" -> TerminalStatus.STARTING
        "running" -> if (live) TerminalStatus.RUNNING else TerminalStatus.RECONNECTING
        "reconnecting" -> TerminalStatus.RECONNECTING
        "exited" -> TerminalStatus.EXITED
        "closed" -> TerminalStatus.CLOSED
        "error", "disconnected" -> TerminalStatus.ERROR
        else -> if (live) TerminalStatus.RUNNING else TerminalStatus.ERROR
    }

    /** The shell's exit code. A shell that a signal ended has none, so it gets the usual 128 + signal. */
    private fun JSONObject.exitCodeOrNull(): Int? = when {
        has("exitCode") && !isNull("exitCode") -> optInt("exitCode")
        has("signal") && !isNull("signal") -> 128 + optInt("signal")
        else -> null
    }

    private fun JSONObject.optNonNullString(key: String): String? {
        if (!has(key) || isNull(key)) return null
        val raw = opt(key) as? String ?: return null
        return raw.trim().takeIf { it.isNotEmpty() }
    }

    private fun parseProgramMeta(root: JSONObject): ProgramMeta {
        val psObj = root.optJSONObject("programState")
        if (psObj != null) {
            val state = (psObj.optNonNullString("state") ?: psObj.optNonNullString("kind"))?.lowercase()
            val title = psObj.optNonNullString("title")
            val message = psObj.optNonNullString("message")
            val blockedKind = psObj.optNonNullString("blockedKind")
            val needsYou = psObj.optBoolean("needsYou", state == "blocked" || state == "waiting_for_input" || blockedKind != null)
            val hasSub = psObj.optBoolean("hasRunningSubprocess", state == "running" || state == "busy" || state == "working")
            return ProgramMeta(
                needsYou = needsYou,
                programState = state,
                hasRunningSubprocess = hasSub,
                programStateTitle = title,
                programStateMessage = message,
            )
        }
        val psStr = root.optNonNullString("programState")?.lowercase()
        val needsYou = root.optBoolean("needsYou", psStr == "blocked" || psStr == "waiting_for_input")
        return ProgramMeta(
            needsYou = needsYou,
            programState = psStr,
            hasRunningSubprocess = root.optBoolean("hasRunningSubprocess", psStr == "running" || psStr == "busy" || psStr == "working"),
            programStateTitle = root.optNonNullString("programStateTitle"),
            programStateMessage = root.optNonNullString("programStateMessage"),
        )
    }

    private fun publish(session: TerminalSessionItem, gen: Long = revisionCounter.incrementAndGet()) {
        synchronized(publishLock) {
            val prev = sessionPublishGen[session.sessionId] ?: 0L
            if (gen < prev) return
            sessionPublishGen[session.sessionId] = gen
            sessionFlows.computeIfAbsent(session.sessionId) { MutableStateFlow(session) }.value = session
        }
    }

    companion object {
        const val DEFAULT_OUTPUT_COALESCE_MS: Long = 16L
    }
}
