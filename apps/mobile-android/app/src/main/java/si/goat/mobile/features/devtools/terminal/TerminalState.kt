package si.goat.mobile.features.devtools.terminal

import si.goat.mobile.features.devtools.TerminalDimensions
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalSnapshot
import si.goat.mobile.features.devtools.TerminalStatus

sealed interface TerminalLoadState {
    data object Idle : TerminalLoadState
    data object Loading : TerminalLoadState
    data class Loaded(val snapshot: TerminalSnapshot) : TerminalLoadState
    data class Failed(val message: String) : TerminalLoadState
}

enum class TerminalQuickKey(
    val label: String,
    val sequence: String,
    val contentDescription: String,
) {
    CTRL_C("Ctrl+C", "\u0003", "Send Control C interrupt"),
    TAB("tab", "\t", "Send Tab"),
    ESCAPE("esc", "\u001B", "Send Escape"),
    ARROW_UP("↑", "\u001B[A", "Send Arrow Up"),
    ARROW_DOWN("↓", "\u001B[B", "Send Arrow Down"),
    ARROW_LEFT("←", "\u001B[D", "Send Arrow Left"),
    ARROW_RIGHT("→", "\u001B[C", "Send Arrow Right"),
    TILDE("~", "~", "Send tilde"),
    PIPE("|", "|", "Send pipe"),
    SLASH("/", "/", "Send slash"),
    DASH("-", "-", "Send dash"),
    HOME("home", "\u001B[H", "Send Home"),
    END("end", "\u001B[F", "Send End"),
    PAGE_UP("pgup", "\u001B[5~", "Send Page Up"),
    PAGE_DOWN("pgdn", "\u001B[6~", "Send Page Down"),
    SHIFT_TAB("⇧tab", "\u001B[Z", "Send Shift Tab"),
    SHIFT_LEFT("⇧←", "\u001B[1;2D", "Send Shift Left"),
}

/** Encodes ASCII control sequences for the sticky Ctrl modifier key. */
object TerminalControlSequence {
    fun encodeCtrl(ch: Char): String? = when (ch) {
        in 'a'..'z' -> (ch.code - 'a'.code + 1).toChar().toString()
        in 'A'..'Z' -> (ch.code - 'A'.code + 1).toChar().toString()
        '[' -> "\u001B"
        '\\' -> "\u001C"
        ']' -> "\u001D"
        '^' -> "\u001E"
        '_' -> "\u001F"
        '@' -> "\u0000"
        '?' -> "\u007F"
        else -> null
    }
}

enum class TerminalAnsiColor {
    STANDARD,
    MUTED,
    BLACK,
    RED,
    GREEN,
    YELLOW,
    BLUE,
    MAGENTA,
    CYAN,
    WHITE,
    BRIGHT_WHITE,
}

data class TerminalStyledSpan(
    val text: String,
    val color: TerminalAnsiColor = TerminalAnsiColor.STANDARD,
    val isBold: Boolean = false,
    val isDim: Boolean = false,
    val foregroundRgb: Int? = null,
    val backgroundRgb: Int? = null,
)

/**
 * Parses ANSI/VT100 escape sequences (CSI SGR including 16-color, 256-color `38;5;N`/`48;5;N`,
 * 24-bit truecolor `38;2;R;G;B`/`48;2;R;G;B`, ITU colon subparameters, SGR 22 bold/dim off,
 * CSI K line erase preserving cursor column, OSC, DCS/PM/APC, charset designations, bare ESC)
 * and Unicode grapheme-cluster-aware `\r` line overwrites (handling surrogate pairs, East Asian
 * double-width glyphs, ZWJ emoji clusters, and skin-tone modifiers).
 */
object TerminalAnsiParser {
    private data class CellStyle(
        val color: TerminalAnsiColor = TerminalAnsiColor.STANDARD,
        val isBold: Boolean = false,
        val isDim: Boolean = false,
        val foregroundRgb: Int? = null,
        val backgroundRgb: Int? = null,
    )

    private data class TerminalCell(
        val text: String,
        val style: CellStyle,
        /** 1 for narrow glyph, 2 for wide (CJK/emoji) lead cell, 0 for trailing continuation cell. */
        val width: Int = 1,
    )

    private val ANSI_16_RGB = intArrayOf(
        0x7A8291, // 0: black (lifted for dark canvas legibility)
        0xF87171, // 1: red
        0x34D399, // 2: green
        0xFBBF24, // 3: yellow
        0x60A5FA, // 4: blue
        0xA78BFA, // 5: magenta
        0x38BDF8, // 6: cyan
        0xECECEC, // 7: white
        0xA3A3A3, // 8: bright black (muted)
        0xFCA5A5, // 9: bright red
        0x6EE7B7, // 10: bright green
        0xFDE047, // 11: bright yellow
        0x93C5FD, // 12: bright blue
        0xC4B5FD, // 13: bright magenta
        0x7DD3FC, // 14: bright cyan
        0xFFFFFF, // 15: bright white
    )

    fun parse(raw: String): List<TerminalStyledSpan> {
        if (!needsControlParsing(raw)) {
            return listOf(TerminalStyledSpan(raw))
        }

        val completedLines = mutableListOf<List<TerminalCell>>()
        var currentLine = mutableListOf<TerminalCell>()
        var cursorCol = 0
        var style = CellStyle()
        var i = 0

        fun blankCellAt(col: Int) {
            if (col in currentLine.indices) {
                currentLine[col] = TerminalCell(" ", CellStyle(), width = 1)
            }
        }

        fun clearOverlapAt(col: Int) {
            if (col !in currentLine.indices) return
            val existing = currentLine[col]
            if (existing.width == 0 && col > 0) {
                blankCellAt(col - 1)
                blankCellAt(col)
            } else if (existing.width == 2 && col + 1 < currentLine.size) {
                blankCellAt(col)
                blankCellAt(col + 1)
            }
        }

        fun ensureColumnExists(col: Int) {
            while (currentLine.size <= col) {
                currentLine.add(TerminalCell(" ", CellStyle(), width = 1))
            }
        }

        fun attachToPrecedingCell(suffix: String): Boolean {
            var target = minOf(cursorCol - 1, currentLine.lastIndex)
            while (target > 0 && currentLine[target].width == 0) {
                target -= 1
            }
            if (target !in currentLine.indices) return false
            val prev = currentLine[target]
            currentLine[target] = prev.copy(text = prev.text + suffix)
            return true
        }

        fun precedingCellEndsWithZwj(): Boolean {
            var target = minOf(cursorCol - 1, currentLine.lastIndex)
            while (target > 0 && currentLine[target].width == 0) {
                target -= 1
            }
            return target in currentLine.indices && currentLine[target].text.endsWith('\u200D')
        }

        fun writeCodePoint(cp: Int) {
            val glyph = String(Character.toChars(cp))
            // Extended grapheme cluster continuation: ZWJ-joined emoji, skin-tone modifiers, VS, combining marks.
            if (precedingCellEndsWithZwj() || isEmojiModifierOrClusterJoiner(cp)) {
                if (attachToPrecedingCell(glyph)) return
            }

            val w = codePointDisplayWidth(cp)
            if (w == 0) {
                attachToPrecedingCell(glyph)
                return
            }

            if (w == 2) {
                ensureColumnExists(cursorCol + 1)
                clearOverlapAt(cursorCol)
                clearOverlapAt(cursorCol + 1)
                currentLine[cursorCol] = TerminalCell(glyph, style, width = 2)
                currentLine[cursorCol + 1] = TerminalCell("", style, width = 0)
                cursorCol += 2
            } else {
                ensureColumnExists(cursorCol)
                clearOverlapAt(cursorCol)
                currentLine[cursorCol] = TerminalCell(glyph, style, width = 1)
                cursorCol += 1
            }
        }

        while (i < raw.length) {
            val ch = raw[i]
            when {
                ch == '\u001B' -> {
                    i += 1
                    if (i >= raw.length) break
                    val next = raw[i].code
                    when {
                        next == 0x5B -> { // CSI: ESC [
                            i += 1
                            val params = StringBuilder()
                            while (i < raw.length && raw[i].code in 0x30..0x3F) {
                                params.append(raw[i])
                                i += 1
                            }
                            while (i < raw.length && raw[i].code in 0x20..0x2F) {
                                i += 1
                            }
                            if (i < raw.length && raw[i].code in 0x40..0x7E) {
                                when (raw[i]) {
                                    'm' -> style = applySgr(params.toString(), style)
                                    'C' -> {
                                        val count = (params.toString().toIntOrNull() ?: 1).coerceAtLeast(1)
                                        cursorCol = (cursorCol + count).coerceAtMost(4096)
                                    }
                                    'D' -> {
                                        val count = (params.toString().toIntOrNull() ?: 1).coerceAtLeast(1)
                                        cursorCol = (cursorCol - count).coerceAtLeast(0)
                                    }
                                    'G' -> {
                                        val col1Based = (params.toString().toIntOrNull() ?: 1).coerceAtLeast(1)
                                        cursorCol = (col1Based - 1).coerceAtMost(4096)
                                    }
                                    'J' -> {
                                        val mode = params.toString().toIntOrNull() ?: 0
                                        if (mode == 2 || mode == 3) {
                                            completedLines.clear()
                                            currentLine.clear()
                                            cursorCol = 0
                                        }
                                    }
                                    'K' -> {
                                        val mode = params.toString().toIntOrNull() ?: 0
                                        when (mode) {
                                            0 -> {
                                                if (cursorCol < currentLine.size) {
                                                    if (cursorCol > 0 && currentLine[cursorCol].width == 0) {
                                                        blankCellAt(cursorCol - 1)
                                                    }
                                                    currentLine.subList(cursorCol, currentLine.size).clear()
                                                }
                                            }
                                            1 -> {
                                                val limit = minOf(cursorCol + 1, currentLine.size)
                                                for (pos in 0 until limit) {
                                                    clearOverlapAt(pos)
                                                    blankCellAt(pos)
                                                }
                                            }
                                            2 -> {
                                                // ECMA-48 CSI 2K erases the entire line without moving the cursor.
                                                currentLine.clear()
                                            }
                                        }
                                    }
                                }
                                i += 1
                            }
                        }
                        next == 0x5D -> { // OSC: ESC ] ... BEL or ESC \
                            i += 1
                            while (i < raw.length) {
                                if (raw[i].code == 0x07) {
                                    i += 1
                                    break
                                }
                                if (raw[i] == '\u001B' && i + 1 < raw.length && raw[i + 1] == '\\') {
                                    i += 2
                                    break
                                }
                                i += 1
                            }
                        }
                        next == 0x50 || next == 0x5E || next == 0x5F -> { // DCS / PM / APC ... ESC \
                            i += 1
                            while (i < raw.length) {
                                if (raw[i] == '\u001B' && i + 1 < raw.length && raw[i + 1] == '\\') {
                                    i += 2
                                    break
                                }
                                i += 1
                            }
                        }
                        next == 0x28 || next == 0x29 || next == 0x2A || next == 0x2B -> { // Charset ESC ( B
                            i += 2
                        }
                        next in 0x30..0x7E -> { // 2-byte escape
                            i += 1
                        }
                    }
                }
                ch == '\r' -> {
                    if (i + 1 < raw.length && raw[i + 1] == '\n') {
                        i += 1
                    } else {
                        cursorCol = 0
                        i += 1
                    }
                }
                ch == '\n' -> {
                    completedLines.add(currentLine)
                    currentLine = mutableListOf()
                    cursorCol = 0
                    i += 1
                }
                ch == '\b' -> {
                    if (cursorCol > 0) cursorCol -= 1
                    i += 1
                }
                ch == '\t' -> {
                    writeCodePoint('\t'.code)
                    i += 1
                }
                else -> {
                    val cp = Character.codePointAt(raw, i)
                    val charCount = Character.charCount(cp)
                    if (!isUnsupportedControlCodePoint(cp)) {
                        writeCodePoint(cp)
                    }
                    i += charCount
                }
            }
        }
        completedLines.add(currentLine)

        val spans = mutableListOf<TerminalStyledSpan>()
        var runStyle: CellStyle? = null
        val runText = StringBuilder()

        fun flushRun() {
            val active = runStyle ?: return
            if (runText.isNotEmpty()) {
                spans.add(
                    TerminalStyledSpan(
                        text = runText.toString(),
                        color = active.color,
                        isBold = active.isBold,
                        isDim = active.isDim,
                        foregroundRgb = active.foregroundRgb,
                        backgroundRgb = active.backgroundRgb,
                    ),
                )
                runText.clear()
            }
        }

        fun appendStyled(text: String, cellStyle: CellStyle) {
            if (text.isEmpty()) return
            if (runStyle != cellStyle) {
                flushRun()
                runStyle = cellStyle
            }
            runText.append(text)
        }

        completedLines.forEachIndexed { lineIdx, cells ->
            if (lineIdx > 0) {
                appendStyled("\n", CellStyle())
            }
            for (cell in cells) {
                if (cell.width > 0) {
                    appendStyled(cell.text, cell.style)
                }
            }
        }
        flushRun()

        return if (spans.isEmpty()) listOf(TerminalStyledSpan("")) else spans
    }

    fun stripAnsi(raw: String): String = parse(raw).joinToString("") { it.text }

    private fun needsControlParsing(raw: String): Boolean {
        for (idx in raw.indices) {
            val code = raw[idx].code
            if (code == 0x7F || (code in 0x80..0x9F)) return true
            if (code < 0x20 && code != '\n'.code && code != '\t'.code) return true
        }
        return false
    }

    private fun isUnsupportedControlCodePoint(cp: Int): Boolean =
        (cp < 0x20 && cp != '\t'.code && cp != '\n'.code) || cp == 0x7F || (cp in 0x80..0x9F)

    private fun isEmojiModifierOrClusterJoiner(cp: Int): Boolean =
        cp == 0x200D || // ZWJ
            cp == 0x20E3 || // Combining enclosing keycap
            cp in 0xFE00..0xFE0F || // Variation selectors
            cp in 0x1F3FB..0x1F3FF || // Fitzpatrick skin-tone modifiers
            cp in 0xE0020..0xE007F // Emoji tag sequences

    private fun codePointDisplayWidth(cp: Int): Int {
        if (cp == 0x200D || cp in 0xFE00..0xFE0F || cp in 0xE0100..0xE01EF) return 0
        val type = Character.getType(cp)
        if (type == Character.NON_SPACING_MARK.toInt() || type == Character.ENCLOSING_MARK.toInt()) {
            return 0
        }
        return if (isWideCodePoint(cp)) 2 else 1
    }

    private fun isWideCodePoint(cp: Int): Boolean =
        cp in 0x1100..0x115F ||
            cp in 0x2329..0x232A ||
            cp in 0x2600..0x27BF ||
            cp in 0x2E80..0x303E ||
            cp in 0x3040..0x33FF ||
            cp in 0x3400..0x4DBF ||
            cp in 0x4E00..0xA4CF ||
            cp in 0xA960..0xA97C ||
            cp in 0xAC00..0xD7A3 ||
            cp in 0xF900..0xFAFF ||
            cp in 0xFE10..0xFE19 ||
            cp in 0xFE30..0xFE6F ||
            cp in 0xFF00..0xFF60 ||
            cp in 0xFFE0..0xFFE6 ||
            cp in 0x1F300..0x1FAFF ||
            cp in 0x20000..0x3FFFD

    private fun applySgr(paramString: String, initial: CellStyle): CellStyle {
        if (paramString.isEmpty()) return CellStyle()
        val tokens = paramString.split(';')
        var state = initial
        var idx = 0

        while (idx < tokens.size) {
            val token = tokens[idx]
            if (token.contains(':')) {
                val sub = token.split(':')
                val head = sub.firstOrNull()?.toIntOrNull()
                if (head == 38 || head == 48) {
                    val rgb = parseExtendedColorSubparams(sub)
                    if (rgb != null) {
                        state = if (head == 38) {
                            state.copy(color = TerminalAnsiColor.STANDARD, foregroundRgb = rgb)
                        } else {
                            state.copy(backgroundRgb = rgb)
                        }
                    }
                }
                idx += 1
                continue
            }

            val code = if (token.isEmpty()) 0 else token.toIntOrNull()
            if (code == null) {
                idx += 1
                continue
            }

            when (code) {
                0 -> {
                    state = CellStyle()
                    idx += 1
                }
                1 -> {
                    state = state.copy(isBold = true)
                    idx += 1
                }
                2 -> {
                    state = state.copy(isDim = true)
                    idx += 1
                }
                22 -> {
                    state = state.copy(isBold = false, isDim = false)
                    idx += 1
                }
                30 -> {
                    state = state.copy(color = TerminalAnsiColor.BLACK, foregroundRgb = null)
                    idx += 1
                }
                31, 91 -> {
                    state = state.copy(color = TerminalAnsiColor.RED, foregroundRgb = null)
                    idx += 1
                }
                32, 92 -> {
                    state = state.copy(color = TerminalAnsiColor.GREEN, foregroundRgb = null)
                    idx += 1
                }
                33, 93 -> {
                    state = state.copy(color = TerminalAnsiColor.YELLOW, foregroundRgb = null)
                    idx += 1
                }
                34, 94 -> {
                    state = state.copy(color = TerminalAnsiColor.BLUE, foregroundRgb = null)
                    idx += 1
                }
                35, 95 -> {
                    state = state.copy(color = TerminalAnsiColor.MAGENTA, foregroundRgb = null)
                    idx += 1
                }
                36, 96 -> {
                    state = state.copy(color = TerminalAnsiColor.CYAN, foregroundRgb = null)
                    idx += 1
                }
                37 -> {
                    state = state.copy(color = TerminalAnsiColor.WHITE, foregroundRgb = null)
                    idx += 1
                }
                90 -> {
                    state = state.copy(color = TerminalAnsiColor.MUTED, foregroundRgb = null)
                    idx += 1
                }
                97 -> {
                    state = state.copy(color = TerminalAnsiColor.BRIGHT_WHITE, foregroundRgb = null)
                    idx += 1
                }
                39 -> {
                    state = state.copy(color = TerminalAnsiColor.STANDARD, foregroundRgb = null)
                    idx += 1
                }
                in 40..47 -> {
                    state = state.copy(backgroundRgb = ANSI_16_RGB[code - 40])
                    idx += 1
                }
                in 100..107 -> {
                    state = state.copy(backgroundRgb = ANSI_16_RGB[code - 100 + 8])
                    idx += 1
                }
                49 -> {
                    state = state.copy(backgroundRgb = null)
                    idx += 1
                }
                38, 48 -> {
                    val isForeground = code == 38
                    val mode = tokens.getOrNull(idx + 1)?.toIntOrNull()
                    when (mode) {
                        5 -> {
                            val colorIndex = tokens.getOrNull(idx + 2)?.toIntOrNull()
                            if (colorIndex != null) {
                                val rgb = xterm256ToRgb(colorIndex)
                                state = if (isForeground) {
                                    state.copy(color = TerminalAnsiColor.STANDARD, foregroundRgb = rgb)
                                } else {
                                    state.copy(backgroundRgb = rgb)
                                }
                                idx += 3
                            } else {
                                idx = tokens.size
                            }
                        }
                        2 -> {
                            val r = tokens.getOrNull(idx + 2)?.toIntOrNull()
                            val g = tokens.getOrNull(idx + 3)?.toIntOrNull()
                            val b = tokens.getOrNull(idx + 4)?.toIntOrNull()
                            if (r != null && g != null && b != null) {
                                val rgb = packRgb(r, g, b)
                                state = if (isForeground) {
                                    state.copy(color = TerminalAnsiColor.STANDARD, foregroundRgb = rgb)
                                } else {
                                    state.copy(backgroundRgb = rgb)
                                }
                                idx += 5
                            } else {
                                idx = tokens.size
                            }
                        }
                        else -> {
                            idx += if (mode != null) 2 else 1
                        }
                    }
                }
                else -> idx += 1
            }
        }
        return state
    }

    private fun parseExtendedColorSubparams(sub: List<String>): Int? {
        val mode = sub.getOrNull(1)?.toIntOrNull() ?: return null
        return when (mode) {
            5 -> sub.getOrNull(2)?.toIntOrNull()?.let(::xterm256ToRgb)
            2 -> {
                val offset = if (sub.size >= 6) 3 else 2
                val r = sub.getOrNull(offset)?.toIntOrNull() ?: return null
                val g = sub.getOrNull(offset + 1)?.toIntOrNull() ?: return null
                val b = sub.getOrNull(offset + 2)?.toIntOrNull() ?: return null
                packRgb(r, g, b)
            }
            else -> null
        }
    }

    fun xterm256ToRgb(index: Int): Int {
        val clamped = index.coerceIn(0, 255)
        if (clamped < 16) return ANSI_16_RGB[clamped]
        if (clamped < 232) {
            val c = clamped - 16
            val rLevel = c / 36
            val gLevel = (c % 36) / 6
            val bLevel = c % 6
            val r = if (rLevel == 0) 0 else 55 + rLevel * 40
            val g = if (gLevel == 0) 0 else 55 + gLevel * 40
            val b = if (bLevel == 0) 0 else 55 + bLevel * 40
            return packRgb(r, g, b)
        }
        val gray = 8 + (clamped - 232) * 10
        return packRgb(gray, gray, gray)
    }

    private fun packRgb(r: Int, g: Int, b: Int): Int =
        (r.coerceIn(0, 255) shl 16) or (g.coerceIn(0, 255) shl 8) or b.coerceIn(0, 255)
}

data class TerminalUiState(
    val commandInput: String = "",
    val draftsBySession: Map<String, String> = emptyMap(),
    val pendingKillSessionId: String? = null,
    val loadState: TerminalLoadState = TerminalLoadState.Idle,
    val isSendingInput: Boolean = false,
    val isReconnecting: Boolean = false,
    val ctrlModifierActive: Boolean = false,
    val metaModifierActive: Boolean = false,
    /** Keys go straight to the shell as they are typed. Off: a line is edited here and sent with Enter. */
    val liveInputEnabled: Boolean = false,
    val pendingRestartSessionId: String? = null,
    val restartingSessionId: String? = null,
    /** The last shell of this screen ended: the screen leaves once it is on top. */
    val exitNavigationPending: Boolean = false,
    /** The grid that fits this phone, and whether a resize to it is still on its way. */
    val localGrid: TerminalDimensions? = null,
    val resizePending: Boolean = false,
    val softWrapEnabled: Boolean = true,
    val browseMode: Boolean = false,
    val pendingScrollToBottomSessionId: String? = null,
    val failedQueuedInputsBySession: Map<String, Int> = emptyMap(),
    val failedQueueErrorBySession: Map<String, String> = emptyMap(),
    val bannerMessage: String? = null,
    val bannerIsError: Boolean = false,
) {
    val snapshot: TerminalSnapshot?
        get() = (loadState as? TerminalLoadState.Loaded)?.snapshot

    val sessions: List<TerminalSessionItem>
        get() = snapshot?.sessions ?: emptyList()

    val activeSession: TerminalSessionItem?
        get() {
            val snap = snapshot ?: return null
            val activeId = snap.activeSessionId
            return snap.sessions.firstOrNull { it.sessionId == activeId } ?: snap.sessions.firstOrNull()
        }

    val pendingModifier: TerminalModifier?
        get() = when {
            ctrlModifierActive -> TerminalModifier.CTRL
            metaModifierActive -> TerminalModifier.META
            else -> null
        }

    /** The shell is over: Reconnect cannot bring it back, Restart starts a new one. */
    val activeSessionEnded: Boolean
        get() = activeSession?.status == TerminalStatus.EXITED || activeSession?.status == TerminalStatus.CLOSED

    val showsFitPill: Boolean
        get() = shouldShowTerminalFitPill(activeSession, localGrid, resizePending)

    val activeFailedQueuedCount: Int
        get() = activeSession?.sessionId?.let { failedQueuedInputsBySession[it] } ?: 0

    val activeFailedQueueError: String?
        get() = activeSession?.sessionId?.let { failedQueueErrorBySession[it] }

    val showsDisconnectedBanner: Boolean
        get() = when (activeSession?.status) {
            TerminalStatus.RECONNECTING,
            TerminalStatus.ERROR,
            TerminalStatus.EXITED,
            TerminalStatus.CLOSED,
            -> true
            else -> false
        }
}

// State changes shared by the terminal view model, kept free of queues and coroutines.

internal fun TerminalUiState.withBanner(message: String?, isError: Boolean = false): TerminalUiState =
    copy(bannerMessage = message, bannerIsError = isError && message != null)

internal fun TerminalUiState.withoutModifiers(): TerminalUiState = copy(ctrlModifierActive = false, metaModifierActive = false)

/** The active session's draft text; "" once it was sent. */
internal fun TerminalUiState.withDraft(text: String): TerminalUiState {
    val id = activeSession?.sessionId
    return copy(commandInput = text, draftsBySession = if (id != null) draftsBySession + (id to text) else draftsBySession)
}

internal fun TerminalUiState.withFailedInputs(sessionId: String, count: Int, error: String): TerminalUiState = copy(
    failedQueuedInputsBySession = failedQueuedInputsBySession + (sessionId to count),
    failedQueueErrorBySession = failedQueueErrorBySession + (sessionId to error),
)

internal fun TerminalUiState.withoutFailedInputs(sessionId: String): TerminalUiState = copy(
    failedQueuedInputsBySession = failedQueuedInputsBySession - sessionId,
    failedQueueErrorBySession = failedQueueErrorBySession - sessionId,
)

/** Updates a session that is already listed. */
internal fun TerminalUiState.withSession(item: TerminalSessionItem): TerminalUiState {
    val snap = snapshot?.takeIf { s -> s.sessions.any { it.sessionId == item.sessionId } } ?: return this
    return copy(
        loadState = TerminalLoadState.Loaded(
            snap.copy(
                revision = snap.revision + 1L,
                activeSessionId = snap.activeSessionId ?: item.sessionId,
                sessions = snap.sessions.map { if (it.sessionId == item.sessionId) item else it },
            ),
        ),
    )
}

/** Puts [item] in the place of [oldId], whose drafts and unsent input move along when the id changed. */
internal fun TerminalUiState.withReplacedSession(oldId: String, item: TerminalSessionItem): TerminalUiState {
    val snap = snapshot ?: return this
    val newId = item.sessionId
    fun <T> Map<String, T>.moved(): Map<String, T> = get(oldId)?.takeIf { newId != oldId }?.let { (this - oldId) + (newId to it) } ?: this
    val slot = listOf(oldId, newId).firstOrNull { id -> snap.sessions.any { it.sessionId == id } }
    val sessions = if (slot == null) snap.sessions + item else snap.sessions.map { if (it.sessionId == slot) item else it }
    val active = snap.activeSessionId?.takeIf { it != oldId } ?: newId
    return copy(
        loadState = TerminalLoadState.Loaded(snap.copy(revision = snap.revision + 1L, activeSessionId = active, sessions = sessions)),
        draftsBySession = draftsBySession.moved(),
        failedQueuedInputsBySession = failedQueuedInputsBySession.moved(),
        failedQueueErrorBySession = failedQueueErrorBySession.moved(),
    )
}

/** Nothing in flight belongs to the next client. */
internal fun TerminalUiState.detached(liveInput: Boolean): TerminalUiState = copy(
    isSendingInput = false,
    isReconnecting = false,
    restartingSessionId = null,
    exitNavigationPending = false,
    resizePending = false,
    liveInputEnabled = liveInput,
    failedQueuedInputsBySession = emptyMap(),
    failedQueueErrorBySession = emptyMap(),
)

/** The host's active terminal, unless it ended while another one still runs. */
internal fun TerminalSnapshot.preferredLiveSessionId(): String? =
    sessions.firstOrNull { it.sessionId == activeSessionId && it.status != TerminalStatus.EXITED && it.status != TerminalStatus.CLOSED }?.sessionId
        ?: sessions.firstOrNull { it.status.isInteractive }?.sessionId
        ?: activeSessionId
