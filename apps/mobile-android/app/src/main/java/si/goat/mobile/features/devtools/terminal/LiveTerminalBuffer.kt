package si.goat.mobile.features.devtools.terminal

import java.util.ArrayDeque
import kotlinx.coroutines.Job
import org.json.JSONObject
import si.goat.mobile.features.devtools.TerminalCursor
import si.goat.mobile.features.devtools.TerminalOutputLine
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalStatus

internal data class TerminalProgramMeta(
    val needsYou: Boolean = false,
    val programState: String? = null,
    val hasRunningSubprocess: Boolean = false,
    val programStateTitle: String? = null,
    val programStateMessage: String? = null,
)

/** The output and state of one terminal. Guarded by the lock of [si.goat.mobile.features.devtools.LiveTerminalFrameState]. */
internal class TerminalBuffer(
    var session: TerminalSessionItem,
    var programMeta: TerminalProgramMeta = TerminalProgramMeta(),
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

    /** The subscription this output came through last. */
    var attachedSubId: String? = null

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

internal fun mapTerminalWireStatus(raw: String, live: Boolean): TerminalStatus = when (raw) {
    "starting" -> TerminalStatus.STARTING
    "running" -> if (live) TerminalStatus.RUNNING else TerminalStatus.RECONNECTING
    "reconnecting" -> TerminalStatus.RECONNECTING
    "exited" -> TerminalStatus.EXITED
    "closed" -> TerminalStatus.CLOSED
    "error", "disconnected" -> TerminalStatus.ERROR
    else -> if (live) TerminalStatus.RUNNING else TerminalStatus.ERROR
}

/** The shell's exit code. A shell that a signal ended has none, so it gets the usual 128 + signal. */
internal fun JSONObject.terminalExitCodeOrNull(): Int? = when {
    has("exitCode") && !isNull("exitCode") -> optInt("exitCode")
    has("signal") && !isNull("signal") -> 128 + optInt("signal")
    else -> null
}

internal fun JSONObject.terminalText(key: String): String? {
    if (!has(key) || isNull(key)) return null
    val raw = opt(key) as? String ?: return null
    return raw.trim().takeIf { it.isNotEmpty() }
}

internal fun parseTerminalProgramMeta(root: JSONObject): TerminalProgramMeta {
    val psObj = root.optJSONObject("programState")
    if (psObj != null) {
        val state = (psObj.terminalText("state") ?: psObj.terminalText("kind"))?.lowercase()
        val title = psObj.terminalText("title")
        val message = psObj.terminalText("message")
        val blockedKind = psObj.terminalText("blockedKind")
        val needsYou = psObj.optBoolean("needsYou", state == "blocked" || state == "waiting_for_input" || blockedKind != null)
        val hasSub = psObj.optBoolean("hasRunningSubprocess", state == "running" || state == "busy" || state == "working")
        return TerminalProgramMeta(
            needsYou = needsYou,
            programState = state,
            hasRunningSubprocess = hasSub,
            programStateTitle = title,
            programStateMessage = message,
        )
    }
    val psStr = root.terminalText("programState")?.lowercase()
    val needsYou = root.optBoolean("needsYou", psStr == "blocked" || psStr == "waiting_for_input")
    return TerminalProgramMeta(
        needsYou = needsYou,
        programState = psStr,
        hasRunningSubprocess = root.optBoolean("hasRunningSubprocess", psStr == "running" || psStr == "busy" || psStr == "working"),
        programStateTitle = root.terminalText("programStateTitle"),
        programStateMessage = root.terminalText("programStateMessage"),
    )
}
