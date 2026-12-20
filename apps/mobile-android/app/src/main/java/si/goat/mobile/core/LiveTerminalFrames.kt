package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

/**
 * Optional live terminal stream & resize seam implemented by [LiveGoatCoreClient] and forwarded by
 * [CutoverGatedGoatCoreClient]. Keeps [GoatCoreClient] fakes untouched while giving
 * [si.goat.mobile.features.terminal.TerminalViewModel] live WS frames and PTY resize RPCs.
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
 * `terminal_exited`, `terminal_resized`) with incremental VT100/PTY `\r` carriage-return handling
 * and ANSI escape preservation.
 */
internal class LiveTerminalFrameState(
    private val clockMs: () -> Long,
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
        val committedLines = ArrayList<TerminalOutputLine>()
        val activeLine = StringBuilder()
        var pendingCarriageReturn: Boolean = false
        var lineCounter: Long = 0L

        fun resetOutput() {
            committedLines.clear()
            activeLine.setLength(0)
            pendingCarriageReturn = false
        }

        fun rebuildOutputLines(): List<TerminalOutputLine> {
            val cap = maxOf(1, session.metadata.scrollbackLimit)
            val totalCommitted = committedLines.size
            val hasActive = activeLine.isNotEmpty()
            val maxCommitted = if (hasActive) (cap - 1).coerceAtLeast(0) else cap
            if (totalCommitted > maxCommitted) {
                committedLines.subList(0, totalCommitted - maxCommitted).clear()
            }
            if (!hasActive) return committedLines.toList()
            val out = ArrayList<TerminalOutputLine>(committedLines.size + 1)
            out.addAll(committedLines)
            out.add(TerminalOutputLine(id = "${session.sessionId}:active:${lineCounter}", text = activeLine.toString()))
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
            committedLines.add(
                TerminalOutputLine(
                    id = "${session.sessionId}:$lineCounter",
                    text = activeLine.toString(),
                ),
            )
            activeLine.setLength(0)
        }
    }

    private val lock = Any()
    private val buffers = LinkedHashMap<String, TerminalBuffer>()
    private val sessionFlows = ConcurrentHashMap<String, MutableStateFlow<TerminalSessionItem?>>()
    private val revisionCounter = AtomicLong(1L)

    fun observeSession(sessionId: String): StateFlow<TerminalSessionItem?> =
        sessionFlows.computeIfAbsent(sessionId) { id ->
            MutableStateFlow(synchronized(lock) { buffers[id]?.session })
        }.asStateFlow()

    fun getSession(sessionId: String): TerminalSessionItem? =
        synchronized(lock) { buffers[sessionId]?.session }

    fun snapshotForThread(
        environmentId: String?,
        threadId: String?,
        preferredActiveId: String? = null,
    ): TerminalSnapshot = synchronized(lock) {
        val rawTid = threadId?.let { HostScopedThreadId.parse(it).threadId }.orEmpty()
        val matching = buffers.values.map { it.session }.filter { s ->
            val envOk = environmentId.isNullOrBlank() || s.environmentId.isBlank() || s.environmentId == environmentId
            val threadOk = rawTid.isEmpty() || s.threadId.isBlank() || HostScopedThreadId.parse(s.threadId).threadId == rawTid
            envOk && threadOk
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

    fun seedSessions(environmentId: String, sessions: List<TerminalSessionItem>) {
        val updated = ArrayList<TerminalSessionItem>(sessions.size)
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
                    updated.add(seeded)
                } else {
                    val merged = existing.session.copy(
                        environmentId = seeded.environmentId.ifBlank { existing.session.environmentId },
                        threadId = seeded.threadId.ifBlank { existing.session.threadId },
                        cwd = seeded.cwd.ifBlank { existing.session.cwd },
                        status = seeded.status,
                        exitCode = seeded.exitCode ?: existing.session.exitCode,
                        dimensions = seeded.dimensions,
                        metadata = existing.session.metadata.copy(
                            title = seeded.metadata.title.ifBlank { existing.session.metadata.title },
                            scrollbackLines = maxOf(seeded.metadata.scrollbackLines, existing.session.outputLines.size),
                        ),
                    )
                    existing.session = merged
                    updated.add(merged)
                }
            }
        }
        for (item in updated) publish(item)
    }

    fun seedSession(environmentId: String, session: TerminalSessionItem): TerminalSessionItem {
        seedSessions(environmentId, listOf(session))
        return getSession(session.sessionId) ?: session
    }

    fun clearScrollback(sessionId: String): TerminalSessionItem? {
        val updated = synchronized(lock) {
            val buf = buffers[sessionId] ?: return null
            buf.resetOutput()
            buf.session = buf.session.copy(
                outputLines = emptyList(),
                metadata = buf.session.metadata.copy(scrollbackLines = 0),
            )
            buf.session
        }
        publish(updated)
        return updated
    }

    fun updateDimensions(sessionId: String, cols: Int, rows: Int): TerminalSessionItem? {
        val clamped = TerminalDimensions(cols = cols.coerceIn(20, 500), rows = rows.coerceIn(5, 200))
        val updated = synchronized(lock) {
            val buf = buffers[sessionId] ?: return null
            buf.session = buf.session.copy(dimensions = clamped)
            buf.session
        }
        publish(updated)
        return updated
    }

    fun removeSession(sessionId: String) {
        synchronized(lock) { buffers.remove(sessionId) }
        sessionFlows[sessionId]?.value = null
    }

    fun clearEnvironment(environmentId: String) {
        val removedIds = synchronized(lock) {
            val ids = buffers.values.filter { it.session.environmentId == environmentId }.map { it.session.sessionId }
            ids.forEach { buffers.remove(it) }
            ids
        }
        removedIds.forEach { id -> sessionFlows[id]?.value = null }
    }

    fun handleTerminalOutput(environmentId: String, root: JSONObject) {
        val terminalId = root.optString("terminalId", "").trim()
        if (terminalId.isEmpty()) return
        val data = root.optString("data", "")
        val reset = root.optBoolean("reset", false)
        val cursorObj = root.optJSONObject("cursor")
        val nowMs = clockMs()
        val updated = synchronized(lock) {
            val buf = getOrCreateBufferLocked(environmentId, terminalId, root)
            if (reset) buf.resetOutput()
            val bells = if (data.isNotEmpty()) buf.appendChunk(data) else 0L
            val nextLines = buf.rebuildOutputLines()
            val prevCursor = buf.session.cursor
            val nextCursor = if (cursorObj != null) {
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
            val nextStatus = if (buf.session.status == TerminalStatus.STARTING || buf.session.status == TerminalStatus.RECONNECTING) {
                TerminalStatus.RUNNING
            } else {
                buf.session.status
            }
            buf.session = buf.session.copy(
                status = nextStatus,
                cursor = nextCursor,
                outputLines = nextLines,
                metadata = buf.session.metadata.copy(
                    scrollbackLines = nextLines.size,
                    bellCount = buf.session.metadata.bellCount + bells,
                    lastOutputAtMs = nowMs,
                ),
            )
            buf.session
        }
        publish(updated)
    }

    fun handleTerminalStatus(environmentId: String, root: JSONObject) {
        val terminalId = root.optString("terminalId", "").trim()
        if (terminalId.isEmpty()) return
        val wireStatus = root.optString("status", "").trim().lowercase()
        val live = root.optBoolean("live", true)
        val exitCode = if (root.has("exitCode") && !root.isNull("exitCode")) root.optInt("exitCode") else null
        val programMeta = parseProgramMeta(root)
        val updated = synchronized(lock) {
            val buf = getOrCreateBufferLocked(environmentId, terminalId, root)
            val mappedStatus = mapWireStatus(wireStatus, live)
            buf.programMeta = programMeta
            buf.session = buf.session.copy(
                status = mappedStatus,
                exitCode = exitCode ?: buf.session.exitCode,
            )
            buf.session
        }
        publish(updated)
    }

    fun handleTerminalExited(environmentId: String, root: JSONObject) {
        val terminalId = root.optString("terminalId", "").trim()
        if (terminalId.isEmpty()) return
        val exitCode = if (root.has("exitCode") && !root.isNull("exitCode")) root.optInt("exitCode") else null
        val reason = root.optString("reason", "").trim()
        val updated = synchronized(lock) {
            val buf = getOrCreateBufferLocked(environmentId, terminalId, root)
            val nextStatus = when (reason.lowercase()) {
                "closed", "user_closed" -> TerminalStatus.CLOSED
                "core_disconnected", "disconnected" -> TerminalStatus.ERROR
                else -> TerminalStatus.EXITED
            }
            buf.programMeta = buf.programMeta.copy(hasRunningSubprocess = false, needsYou = false)
            buf.session = buf.session.copy(
                status = nextStatus,
                exitCode = exitCode ?: buf.session.exitCode,
            )
            buf.session
        }
        publish(updated)
    }

    fun handleTerminalResized(environmentId: String, root: JSONObject) {
        val terminalId = root.optString("terminalId", "").trim()
        if (terminalId.isEmpty()) return
        val cols = root.optInt("cols", 0)
        val rows = root.optInt("rows", 0)
        if (cols <= 0 || rows <= 0) return
        val updated = synchronized(lock) {
            val buf = getOrCreateBufferLocked(environmentId, terminalId, root)
            buf.session = buf.session.copy(
                dimensions = TerminalDimensions(
                    cols = cols.coerceIn(20, 500),
                    rows = rows.coerceIn(5, 200),
                ),
            )
            buf.session
        }
        publish(updated)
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
        val threadId = root.optString("threadId", "").trim()
        val cwd = root.optString("cwd", "~").ifBlank { "~" }
        val title = root.optString("title", "Shell").ifBlank { "Shell" }
        val initial = TerminalSessionItem(
            sessionId = terminalId,
            environmentId = environmentId,
            threadId = threadId,
            cwd = cwd,
            status = TerminalStatus.RUNNING,
            metadata = TerminalMetadata(title = title, scrollbackLines = 0),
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

    private fun parseProgramMeta(root: JSONObject): ProgramMeta {
        val psObj = root.optJSONObject("programState")
        if (psObj != null) {
            val state = psObj.optString("state", psObj.optString("kind", "")).trim().ifEmpty { null }
            val title = psObj.optString("title", "").trim().ifEmpty { null }
            val message = psObj.optString("message", "").trim().ifEmpty { null }
            val needsYou = psObj.optBoolean("needsYou", state == "blocked" || state == "waiting_for_input")
            val hasSub = psObj.optBoolean("hasRunningSubprocess", state == "running" || state == "busy")
            return ProgramMeta(
                needsYou = needsYou,
                programState = state,
                hasRunningSubprocess = hasSub,
                programStateTitle = title,
                programStateMessage = message,
            )
        }
        val psStr = root.optString("programState", "").trim().ifEmpty { null }
        val needsYou = root.optBoolean("needsYou", psStr == "blocked" || psStr == "waiting_for_input")
        return ProgramMeta(
            needsYou = needsYou,
            programState = psStr,
            hasRunningSubprocess = root.optBoolean("hasRunningSubprocess", psStr == "running" || psStr == "busy"),
            programStateTitle = root.optString("programStateTitle", "").trim().ifEmpty { null },
            programStateMessage = root.optString("programStateMessage", "").trim().ifEmpty { null },
        )
    }

    private fun publish(session: TerminalSessionItem) {
        sessionFlows.computeIfAbsent(session.sessionId) { MutableStateFlow(session) }.value = session
    }
}
